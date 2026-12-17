#!/usr/bin/env python3
"""Sanitizer and checked-runtime qualification (#816).

Runs one lane from scripts/sanitizer_lanes.json through scripts/check_coverage.py and writes an
attributable summary: commit, tool versions, flags, collector, sanitizer options, the suites with
executed test counts, skips, sanitizer report files and the unsupported combinations.

The lane fails when
- a test fails or check_coverage reports missing mandatory coverage (skips, ignored tests),
- a mandatory suite executed no test,
- the sanitizer wrote a report that is not listed in known_findings (an unexplained finding).

Raw sanitizer reports stay in <out>/<lane>-<stamp>/reports/; the summary only carries their
SHA-256, sanitizer kind and whether they were explained, so it can be published while findings
are triaged privately (SECURITY.md).

    python3 scripts/qualify_sanitizers.py --lane asan
"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LANES = ROOT / "scripts" / "sanitizer_lanes.json"
TOOLS = {
    "clang": ["clang", "--version"], "llc": ["llc", "--version"], "rustc": ["rustc", "--version"],
    "cargo": ["cargo", "--version"], "python3": [sys.executable, "--version"],
}


def version(cmd):
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
        lines = [line.strip() for line in (out.stdout or out.stderr).splitlines() if line.strip()]
        if cmd[0] == "llc":
            lines = [line for line in lines if "version" in line.lower()]
        return lines[0][:180] if lines and out.returncode == 0 else None
    except (OSError, subprocess.SubprocessError):
        return None


def commit():
    try:
        head = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True,
                              text=True, check=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", str(ROOT), "status", "--porcelain", "--untracked-files=no"],
                               capture_output=True, text=True, check=True).stdout.strip()
        return {"sha": head, "dirty": bool(dirty)}
    except (OSError, subprocess.CalledProcessError):
        return {"sha": None, "dirty": None}


def cargo_command(suites):
    tests = [arg for s in suites for arg in ("--test", s)]
    return ["cargo", "test", "--release", "-p", "tinox", "--no-fail-fast", *tests, "--", "--show-output"]


def classify(text):
    m = re.search(r"(AddressSanitizer|ThreadSanitizer|UndefinedBehaviorSanitizer|LeakSanitizer): (data race|[\w-]+)",
                  text)
    return f"{m[1]}: {m[2]}" if m else "unknown"


def explained(text, known):
    for entry in known:
        if re.search(entry["pattern"], text):
            return entry
    return None


def qualify(lane_name, *, lanes_file=LANES, out=ROOT / "target" / "qualification", command=None,
            coverage_script=ROOT / "scripts" / "check_coverage.py"):
    spec = json.loads(Path(lanes_file).read_text())
    lane = spec["lanes"][lane_name]
    run_dir = Path(out) / f"{lane_name}-{time.strftime('%Y%m%dT%H%M%S')}-{os.getpid()}"
    reports = run_dir / "reports"
    reports.mkdir(parents=True)
    env = dict(os.environ, TINOX_CFLAGS=lane["cflags"], TINOX_QUALIFICATION_REPORTS=str(reports))
    options = {k: v.replace("{reports}", str(reports)) for k, v in lane["options"].items()}
    env.update(options)
    suites = list(lane["suites"])
    cmd = command or cargo_command(suites)
    started = time.time()
    # Optional policy: check_coverage still fails real errors and empty runs, but each skip is
    # judged here against the lane's allowed_skips instead of failing outright.
    proc = subprocess.run([sys.executable, str(coverage_script), "--lane", f"sanitizer-{lane_name}",
                           "--policy", "optional", "--out", str(run_dir), "--", *cmd], env=env, capture_output=True, text=True,
                          cwd=ROOT)
    (run_dir / "output.log").write_text(proc.stdout + proc.stderr)
    errors = []
    coverage = None
    m = re.search(r"^Coverage report: (.+)$", proc.stdout, re.M)
    if m and Path(m[1]).is_file():
        coverage = json.loads(Path(m[1]).read_text())
        errors += coverage["errors"]
    else:
        errors.append(f"check_coverage produced no report (exit {proc.returncode})")
    allowed = lane.get("allowed_skips", [])
    skips = []
    for item in (coverage or {}).get("internally_skipped", []) + (coverage or {}).get("ignored", []):
        rule = next((a for a in allowed if re.search(rf"(^|/){re.escape(a['suite'])}(\.rs)?$", item["suite"])
                     and re.search(a["pattern"], item["reason"])), None)
        skips.append({**item, "exception": rule and rule["reason"]})
        if not rule:
            errors.append(f"mandatory coverage missing: {item['suite']} {item['test']} {item['reason']}")
    executed = {}
    for suite in suites:
        executed[suite] = sum(n for name, n in (coverage or {}).get("executed", {}).items()
                              if re.search(rf"(^|/){re.escape(suite)}(\.rs|-[0-9a-f]+)?$", name))
        if executed[suite] == 0:
            errors.append(f"mandatory suite {suite} executed no test")
    findings = []
    for path in sorted(reports.iterdir()):
        text = path.read_text(errors="replace")
        known = explained(text, spec.get("known_findings", []))
        findings.append({"file": path.name, "sha256": hashlib.sha256(text.encode()).hexdigest(),
                         "kind": classify(text), "explained_by": known and known["issue"]})
        if not known:
            errors.append(f"unexplained sanitizer report {path.name} ({classify(text)})")
    summary = {
        "schema": 1, "lane": lane_name, "commit": commit(), "github_run": os.getenv("GITHUB_RUN_ID"),
        "tools": {name: version(cmd) for name, cmd in TOOLS.items()},
        "flags": {"TINOX_CFLAGS": lane["cflags"], **options}, "collector": lane["collector"],
        "suites": [{"name": s, "covers": lane["suites"][s], "executed": executed[s]} for s in suites],
        "skipped": skips,
        "failed": (coverage or {}).get("failed", []), "findings": findings,
        "unsupported": spec.get("unsupported", []), "duration_seconds": round(time.time() - started),
        "errors": errors, "result": "failed" if errors else "passed",
    }
    (run_dir / "qualification.json").write_text(json.dumps(summary, indent=1) + "\n")
    return summary, run_dir


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--lane", required=True, choices=sorted(json.loads(LANES.read_text())["lanes"]))
    ap.add_argument("--out", type=Path, default=ROOT / "target" / "qualification")
    args = ap.parse_args(argv)
    summary, run_dir = qualify(args.lane, out=args.out)
    for s in summary["suites"]:
        print(f"{s['name']:<28} {s['covers']:<32} executed={s['executed']}")
    for f in summary["findings"]:
        print(f"report {f['file']}: {f['kind']} ({'explained by ' + f['explained_by'] if f['explained_by'] else 'UNEXPLAINED'})")
    for e in summary["errors"]:
        print("error:", e, file=sys.stderr)
    print(f"qualification {args.lane}: {summary['result']} ({run_dir / 'qualification.json'})")
    return 0 if summary["result"] == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
