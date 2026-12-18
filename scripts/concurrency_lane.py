#!/usr/bin/env python3
"""Repeatable concurrency qualification lane (#802).

Runs selected timing-sensitive fixtures from tests/e2e (listed in scripts/concurrency_lane.json:
scheduled work, collector export, cancellation, service shutdown) many times each and records
every individual run.

- Each fixture is built once with the given compiler, then run --runs times (default 40) with a
  bounded deadline. The runs of all fixtures are interleaved in an order derived from --seed, so a
  failure can be replayed with the same seed.
- Every run gets its own process group. On a timeout the whole group is killed, and after every
  run the lane checks that no process of that group survives; a leftover is a failure.
- The fixtures bind OS-assigned ports themselves (httpServerCreate(0)); the lane passes no ports.
- results.json records commit, seed, resource settings (CPUs, affinity, load, rlimits, TINOX_*
  environment) and each run's outcome, duration and exit code. Output of a failed run is kept in
  diagnostics/.
- --retries N re-runs a failed run up to N times. Retries are recorded separately; the verdict is
  decided by the initial runs only, so a retry can never turn a failure into a pass.
- --inject-failure NAME expects an impossible extra output line from that fixture, proving that a
  failing run fails the lane and keeps its diagnostics.

    python3 scripts/concurrency_lane.py run --tinox target/release/tinox
    python3 scripts/concurrency_lane.py run --tinox target/release/tinox --select task_scopes --runs 5
"""
import argparse
import json
import os
import random
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG = ROOT / "scripts" / "concurrency_lane.json"
E2E = ROOT / "tests" / "e2e"
INJECTED = "INJECTED FAILURE: this line is never printed"


class LaneError(Exception):
    pass


def parse_expectations(source):
    lines, contains, exit_code, requires = [], [], 0, []
    for raw in source.splitlines():
        t = raw.strip()
        if t.startswith("// expect-exit:"):
            exit_code = int(t[len("// expect-exit:"):].strip())
        elif t.startswith("// expect-contains:"):
            contains.append(t[len("// expect-contains:"):].strip())
        elif t.startswith("// expect:"):
            value = t[len("// expect:"):]
            lines.append(value[1:] if value.startswith(" ") else value)
        elif t.startswith("// requires:"):
            requires.append(t[len("// requires:"):].strip())
        elif t.startswith(("// args:", "// db:", "// mode:")):
            raise LaneError(f"unsupported directive for the lane: {t}")
    if not lines and not contains and exit_code == 0:
        raise LaneError("no expectations")
    return {"lines": lines, "contains": contains, "exit": exit_code, "requires": requires}


def check_output(expect, exit_code, output):
    errors = []
    if exit_code != expect["exit"]:
        errors.append(f"exit code: expected {expect['exit']}, got {exit_code}")
    actual = output.rstrip("\n")
    if expect["lines"] and actual != "\n".join(expect["lines"]):
        errors.append("output mismatch")
    errors += [f"output does not contain {n!r}" for n in expect["contains"] if n not in actual]
    return errors


def group_alive(pgid):
    try:
        os.killpg(pgid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def run_once(exe, cwd, timeout):
    """Runs exe in its own process group; returns (exit code or None on timeout, output, ms, leftover)."""
    start = time.monotonic()
    proc = subprocess.Popen([str(exe)], cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, start_new_session=True)
    try:
        out, _ = proc.communicate(timeout=timeout)
        code = proc.returncode
    except subprocess.TimeoutExpired:
        # The program itself may already have exited while a child it left behind keeps the
        # output pipe open: that is a surviving process, not a slow program.
        exited = proc.poll()
        os.killpg(proc.pid, signal.SIGKILL)
        out, _ = proc.communicate()
        ms = round((time.monotonic() - start) * 1000, 1)
        if exited is not None:
            return exited, out.decode("utf-8", "replace"), ms, True
        return None, out.decode("utf-8", "replace"), ms, False
    ms = round((time.monotonic() - start) * 1000, 1)
    leftover = group_alive(proc.pid)
    if leftover:  # reap the stragglers so they cannot disturb the next run
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    return code, out.decode("utf-8", "replace"), ms, leftover


def resources():
    def limit(name):
        soft, hard = resource.getrlimit(getattr(resource, name))
        return [soft, hard]
    return {
        "cpu_count": os.cpu_count(),
        "affinity": len(os.sched_getaffinity(0)),
        "loadavg": list(os.getloadavg()),
        "rlimit_nofile": limit("RLIMIT_NOFILE"),
        "rlimit_nproc": limit("RLIMIT_NPROC"),
        "env": {k: v for k, v in sorted(os.environ.items()) if k.startswith("TINOX_")},
    }


def commit():
    def git(*args):
        r = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)
        return r.stdout.strip() if r.returncode == 0 else None
    status = git("status", "--porcelain", "--untracked-files=no")
    return {"sha": git("rev-parse", "HEAD"), "dirty": bool(status) if status is not None else None}


def build(tinox, name, work, inject, timeout, e2e=E2E):
    src = Path(e2e) / name
    if not (src / "Main.tnx").is_file():
        raise LaneError(f"{name}: tests/e2e/{name}/Main.tnx not found")
    case = work / name
    shutil.copytree(src, case)
    expect = parse_expectations((case / "Main.tnx").read_text())
    if inject:
        expect["lines"].append(INJECTED)
    started = time.monotonic()
    result = subprocess.run([str(tinox), "build", "Main.tnx", "-o", "app"], cwd=case,
                            capture_output=True, text=True, timeout=timeout)
    if result.returncode:
        raise LaneError(f"{name}: build failed\n{result.stdout}{result.stderr}")
    return case, expect, round(time.monotonic() - started, 2)


def run_lane(args):
    config = json.loads(Path(args.config).read_text())
    fixtures = config["fixtures"]
    if args.select:
        wanted = set(args.select.split(","))
        unknown = wanted - {f["name"] for f in fixtures}
        if unknown:
            raise LaneError(f"not in the lane: {', '.join(sorted(unknown))}")
        fixtures = [f for f in fixtures if f["name"] in wanted]
    runs = args.runs or config["runs"]
    timeout = args.timeout or config["run_timeout_s"]
    seed = args.seed if args.seed is not None else random.SystemRandom().randrange(2**32)
    tinox = Path(args.tinox).resolve(strict=True)
    stamp = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
    out = Path(args.out or ROOT / "target" / "qualification" / f"concurrency-{stamp}")
    (out / "diagnostics").mkdir(parents=True, exist_ok=True)
    report = {"lane": "concurrency", "issue": 802, "commit": commit(), "compiler": str(tinox),
              "seed": seed, "runs_per_fixture": runs, "run_timeout_s": timeout, "retries": args.retries,
              "injected_failure": args.inject_failure, "resources": resources(), "fixtures": {}, "runs": []}
    work = Path(tempfile.mkdtemp(prefix="tinox-concurrency-lane-"))
    try:
        built = {}
        for f in fixtures:
            case, expect, secs = build(tinox, f["name"], work, f["name"] == args.inject_failure,
                                       config["build_timeout_s"], args.e2e_dir)
            built[f["name"]] = (case, expect)
            report["fixtures"][f["name"]] = {"category": f["category"], "build_s": secs,
                                             "passed": 0, "failed": 0, "retried_passes": 0}
        schedule = [(name, i) for name in built for i in range(runs)]
        random.Random(seed).shuffle(schedule)
        for name, index in schedule:
            case, expect = built[name]
            attempt = 0
            while True:
                code, output, ms, leftover = run_once(case / "app", case, timeout)
                errors = ["timeout"] if code is None else check_output(expect, code, output)
                if leftover:
                    errors.append("process group survived the run")
                entry = {"fixture": name, "run": index, "attempt": attempt, "outcome": "pass" if not errors else "fail",
                         "exit": code, "duration_ms": ms, "errors": errors}
                if errors:
                    diag = out / "diagnostics" / f"{name}-run{index}-attempt{attempt}.txt"
                    diag.write_text(f"errors: {errors}\nexpected:\n" + "\n".join(expect["lines"]) + f"\n--- actual ---\n{output}")
                    entry["diagnostics"] = str(diag.relative_to(out))
                report["runs"].append(entry)
                stats = report["fixtures"][name]
                if attempt == 0:
                    stats["passed" if not errors else "failed"] += 1
                elif not errors:
                    stats["retried_passes"] += 1
                if not errors or attempt >= args.retries:
                    break
                attempt += 1
    finally:
        shutil.rmtree(work, ignore_errors=True)
    for name, stats in report["fixtures"].items():
        ms = sorted(r["duration_ms"] for r in report["runs"] if r["fixture"] == name and r["attempt"] == 0)
        stats["duration_ms"] = {"min": ms[0], "median": ms[len(ms) // 2], "max": ms[-1]} if ms else None
    report["verdict"] = "pass" if all(s["failed"] == 0 for s in report["fixtures"].values()) else "fail"
    (out / "results.json").write_text(json.dumps(report, indent=2) + "\n")
    for name, s in report["fixtures"].items():
        d = s["duration_ms"] or {}
        print(f"{name:26} {s['category']:17} {s['passed']:3} pass {s['failed']:3} fail "
              f"(retried passes {s['retried_passes']}) median {d.get('median')} ms max {d.get('max')} ms")
    print(f"verdict: {report['verdict']} (seed {seed}) -> {out / 'results.json'}")
    return 0 if report["verdict"] == "pass" else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run")
    run.add_argument("--tinox", required=True)
    run.add_argument("--config", default=str(CONFIG))
    run.add_argument("--select", help="comma-separated fixture names (default: all)")
    run.add_argument("--runs", type=int, help="runs per fixture (default from the config, 40)")
    run.add_argument("--timeout", type=float, help="seconds per run")
    run.add_argument("--seed", type=int)
    run.add_argument("--retries", type=int, default=0)
    run.add_argument("--inject-failure", metavar="NAME")
    run.add_argument("--out")
    run.add_argument("--e2e-dir", default=str(E2E), help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.runs is not None and args.runs < 1:
        parser.error("--runs must be positive")
    if args.retries < 0:
        parser.error("--retries must not be negative")
    if args.inject_failure and args.select and args.inject_failure not in args.select.split(","):
        parser.error("--inject-failure must name a selected fixture")
    try:
        return run_lane(args)
    except LaneError as e:
        print(f"concurrency lane: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
