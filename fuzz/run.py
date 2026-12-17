#!/usr/bin/env python3
"""Fuzz campaign runner with an auditable report (#817).

For every target listed in fuzz/targets.json:

1. build it (fuzz/<target>/build.sh);
2. replay every seed and every reviewed regression case once (fuzz/<target>/seeds/, regressions/);
3. fuzz it for the time budget. Each libFuzzer process runs single-process (the -fork coordinator of
   clang 23's libFuzzer crashes in GlobalEnv::secondsSinceProcessStartUp when it finishes); after a
   resource-limit stop (rss limit under -DTINOX_NO_GC, see Makefile) the runner starts a new process
   on the shared corpus until the budget is spent.

Every target gets exactly one status. Only `clean` and `resource-limit` count as a completed run;
anything else, including a mandatory target that never ran, fails the campaign:

  clean              fuzzed for the budget, no finding
  resource-limit     no finding; at least one process stopped on the rss limit and was restarted
  crash              crash-*/leak-* artifact (a real finding)
  timeout            timeout-* artifact (a single input exceeded -timeout)
  regression-failed  a seed or regression case crashes on replay
  unexplained        a process exited non-zero without an artifact that explains it
  did-not-terminate  a process outlived budget + grace and was killed
  not-executed       the target never executed an input (zero runs reported)
  build-failed       build.sh failed or produced no binary (infrastructure)

Artifacts stay in fuzz/<target>/artifacts/ (git-ignored); the report lists only their names and hashes,
so it can be published while the inputs are triaged privately (SECURITY.md).

    python3 fuzz/run.py --seconds 60 --report fuzz-report.json     # full campaign
    python3 fuzz/run.py --replay-only --report replay-report.json    # seeds + regressions only
"""
import argparse
import concurrent.futures
import hashlib
import json
import math
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
PASSING = {"clean", "resource-limit"}
GRACE_SECONDS = 60
DONE = re.compile(r"^Done (\d+) runs in")
PROGRESS = re.compile(r"^#(\d+)\s")  # status lines; the only count left when a process stops on the rss limit
EXECUTED = re.compile(r"^Executed .* in \d+ ms")


def digest(paths):
    h = hashlib.sha256()
    for p in sorted(paths, key=lambda p: (p.parent.name, p.name)):
        h.update(p.parent.name.encode() + b"/" + p.name.encode() + b"\0")
        h.update(hashlib.sha256(p.read_bytes()).digest())
    return h.hexdigest()


def files(directory):
    return sorted(p for p in directory.glob("*") if p.is_file()) if directory.is_dir() else []


def tool_version(cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=30).stdout.splitlines()[0]
    except (OSError, IndexError, subprocess.SubprocessError):
        return None


class Target:
    def __init__(self, root, spec, seconds, env):
        self.name = spec["name"]
        self.dir = root / self.name
        self.mandatory = spec.get("mandatory", True)
        self.seconds = seconds
        self.env = env
        self.binary = self.dir / spec.get("binary", f"{self.name}_fuzzer")
        self.seeds = files(self.dir / "seeds")
        self.regressions = files(self.dir / "regressions")
        self.result = {"target": self.name, "mandatory": self.mandatory, "budget_seconds": seconds,
                       "seeds": len(self.seeds), "regressions": len(self.regressions),
                       "seed_version": digest(self.seeds + self.regressions), "status": None,
                       "runs": 0, "processes": [], "artifacts": [], "detail": None}

    def fail(self, status, detail):
        self.result["status"] = status
        self.result["detail"] = detail
        return self.result

    def build(self):
        script = self.dir / "build.sh"
        if not script.is_file():
            return "no build.sh"
        try:
            self.binary.unlink()
        except FileNotFoundError:
            pass
        p = subprocess.run(["bash", str(script)], capture_output=True, text=True, env=self.env)
        if p.returncode != 0:
            return f"build.sh exited {p.returncode}: {(p.stdout + p.stderr).strip()[-400:]}"
        if not os.access(self.binary, os.X_OK):
            return f"build.sh produced no executable {self.binary.name}"
        return None

    def replay(self):
        """Every seed and regression case must execute once without a crash."""
        cases = self.seeds + self.regressions
        if not cases:
            return None
        p = subprocess.run([str(self.binary), "-detect_leaks=0", *map(str, cases)], capture_output=True,
                           text=True, env=self.env, timeout=600)
        executed = sum(1 for line in p.stderr.splitlines() if EXECUTED.match(line))
        if p.returncode != 0:
            return f"replay exited {p.returncode}: {p.stderr.strip()[-400:]}"
        if executed != len(cases):
            return f"replay executed {executed} of {len(cases)} cases"
        return None

    def fuzz(self):
        artifacts = self.dir / "artifacts"
        corpus = self.dir / "corpus"
        shutil.rmtree(artifacts, ignore_errors=True)
        artifacts.mkdir(parents=True)
        corpus.mkdir(parents=True, exist_ok=True)
        deadline = time.monotonic() + self.seconds
        restarted = False
        while True:
            left = deadline - time.monotonic()
            if left < 0.5:
                break
            remaining = math.ceil(left)
            before = {p.name for p in artifacts.iterdir()}
            cmd = [str(self.binary), f"-max_total_time={remaining}", "-rss_limit_mb=2048", "-timeout=25",
                   "-detect_leaks=0", "-print_final_stats=1", f"-artifact_prefix={artifacts}/",
                   str(corpus), *[str(d) for d in (self.dir / "seeds", self.dir / "regressions") if d.is_dir()]]
            started = time.monotonic()
            try:
                p = subprocess.run(cmd, capture_output=True, text=True, env=self.env,
                                   timeout=remaining + GRACE_SECONDS)
            except subprocess.TimeoutExpired:
                return self.fail("did-not-terminate", f"killed after {remaining + GRACE_SECONDS} s")
            runs = 0
            for line in p.stderr.splitlines():
                m = DONE.match(line) or PROGRESS.match(line)
                if m:
                    runs = max(runs, int(m.group(1)))
            new = sorted(p.name for p in artifacts.iterdir() if p.name not in before)
            proc = {"exit": p.returncode, "seconds": round(time.monotonic() - started, 1), "runs": runs,
                    "artifacts": new}
            self.result["processes"].append(proc)
            self.result["runs"] += runs
            for name in new:
                self.result["artifacts"].append(
                    {"name": name, "sha256": hashlib.sha256((artifacts / name).read_bytes()).hexdigest()})
            findings = [n for n in new if n.startswith(("crash-", "leak-"))]
            if findings:
                return self.fail("crash", f"{len(findings)} crash/leak artifact(s)")
            if any(n.startswith("timeout-") for n in new):
                return self.fail("timeout", "an input exceeded -timeout=25")
            if p.returncode == 0:
                continue
            if any(n.startswith(("oom-", "slow-unit-")) for n in new) or "out-of-memory" in p.stderr:
                restarted = True
                continue
            return self.fail("unexplained", f"exit {p.returncode} without an artifact: {p.stderr.strip()[-300:]}")
        if self.result["runs"] == 0:
            return self.fail("not-executed", "no input was executed")
        self.result["status"] = "resource-limit" if restarted else "clean"
        return self.result


def campaign(root, manifest, seconds, replay_only=False, parallel=4, only=None):
    specs = json.loads(Path(manifest).read_text())["targets"]
    if only:
        unknown = set(only) - {s["name"] for s in specs}
        if unknown:
            raise SystemExit(f"unknown target(s): {', '.join(sorted(unknown))}")
        specs = [s for s in specs if s["name"] in only]
    env = dict(os.environ, ASAN_OPTIONS="detect_leaks=0")
    targets = [Target(Path(root), s, seconds, env) for s in specs]
    # Build and replay sequentially (builds share target/ and the package cache), then fuzz in parallel.
    ready = []
    for t in targets:
        problem = t.build()
        if problem:
            t.fail("build-failed", problem)
            continue
        problem = t.replay()
        if problem:
            t.fail("regression-failed", problem)
            continue
        if replay_only:
            t.result.update(status="clean", detail="replay only")
            continue
        ready.append(t)
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, parallel)) as pool:
        list(pool.map(lambda t: t.fuzz(), ready))
    results = [t.result for t in targets]
    for r in results:
        if r["status"] is None:  # defensive: a target that was never classified cannot pass
            r["status"], r["detail"] = "not-executed", "never classified"
    missing = [r["target"] for r in results if r["mandatory"] and r["status"] not in PASSING]
    return {"schema": 1, "mode": "replay" if replay_only else "fuzz", "budget_seconds_per_target": seconds,
            "targets": results, "failed_mandatory": missing, "ok": not missing}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--seconds", type=int, default=60, help="fuzzing budget per target")
    ap.add_argument("--replay-only", action="store_true", help="build and replay seeds/regressions only")
    ap.add_argument("--parallel", type=int, default=4)
    ap.add_argument("--only", action="append", help="restrict to these targets (repeatable)")
    ap.add_argument("--manifest", default=str(HERE / "targets.json"))
    ap.add_argument("--root", default=str(HERE))
    ap.add_argument("--report", help="write the JSON report here")
    args = ap.parse_args(argv)
    report = campaign(args.root, args.manifest, args.seconds, args.replay_only, args.parallel, args.only)
    report["commit"] = tool_version(["git", "-C", str(HERE), "rev-parse", "HEAD"])
    report["clang"] = tool_version(["clang", "--version"])
    if args.report:
        Path(args.report).write_text(json.dumps(report, indent=1) + "\n")
    for r in report["targets"]:
        extra = f" ({r['detail']})" if r["detail"] else ""
        print(f"{r['target']:<10} {r['status']:<18} runs={r['runs']:<10} processes={len(r['processes'])}{extra}")
    print("campaign: " + ("PASS" if report["ok"] else "FAIL, not completed: " + ", ".join(report["failed_mandatory"])))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
