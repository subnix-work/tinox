#!/usr/bin/env python3
"""Reproducible performance regression protocol (#819).

One result format and one comparison rule for compiler, application and runtime benchmarks.

  run        measure the kernels in workloads.json with one toolchain; writes a raw result file
  ingest     convert service_latency/run_bench.py result files (one file = one sample) into the format
  calibrate  derive per-metric thresholds from repeated baseline result files
  compare    baseline vs candidate under calibrated thresholds -> pass | fail | inconclusive

Exit codes of `compare`: 0 pass, 1 fail (regression, checksum mismatch, failed samples, or a
mismatch in protocol or inputs), 2 inconclusive (noise above the threshold, or too few samples).
Only 0 qualifies a candidate. Every failed or skipped measurement stays in the result file.
See README.md.
"""
import argparse
import hashlib
import json
import os
import platform
import random
import re
import shlex
import statistics
import subprocess
import sys
import time

PROTOCOL_VERSION = 1
HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
# Floor for any calibrated threshold: below this, a "regression" is within timer/scheduler
# resolution of the ms-granular in-process clock on ~250 ms kernels.
MIN_THRESHOLD = 0.03
# A calibrated threshold is this many times the worst between-run spread of baseline medians.
SPREAD_FACTOR = 3.0
MIN_SAMPLES = 5
# A candidate is inconclusive when its IQR/median exceeds this many times the worst baseline run's.
NOISE_FACTOR = 2.0
CHECKSUM_RE = re.compile(r"checksum=(-?\d+) elapsed_ms=(\d+)")


def sh(cmd):
    try:
        return subprocess.run(cmd, shell=True, capture_output=True, text=True, timeout=20).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return ""


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        h.update(f.read())
    return h.hexdigest()


def load_workloads(path):
    with open(path) as f:
        spec = json.load(f)
    if spec.get("protocol") != PROTOCOL_VERSION:
        raise SystemExit(f"{path}: protocol {spec.get('protocol')} != {PROTOCOL_VERSION}")
    return spec["workloads"]


def input_hash(workload_dir):
    """Hash of every source file of a kernel: the input version that results are tied to."""
    h = hashlib.sha256()
    for name in sorted(os.listdir(workload_dir)):
        if name.endswith(".tnx") or name == "tinox.toml":
            h.update(name.encode() + b"\0")
            with open(os.path.join(workload_dir, name), "rb") as f:
                h.update(f.read())
    return h.hexdigest()


def machine_metadata(tinox, cpus):
    return {
        "date_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "git_commit": sh(f"git -C {shlex.quote(REPO)} rev-parse HEAD"),
        "git_dirty": bool(sh(f"git -C {shlex.quote(REPO)} status --porcelain -- crates runtime")),
        "toolchain": {
            "tinox": (sh(f"{shlex.quote(tinox)} --version").splitlines() or [""])[0],
            "tinox_sha256": sha256_file(tinox) if os.path.exists(tinox) else None,
            "clang": (sh("clang --version").splitlines() or [""])[0],
            "libgc": sh("pacman -Q gc 2>/dev/null") or sh("dpkg -s libgc1 2>/dev/null | grep ^Version"),
            "build_mode": "release",
        },
        "hardware": {
            "cpu_model": sh("grep -m1 'model name' /proc/cpuinfo | cut -d: -f2").strip(),
            "logical_cores": os.cpu_count(),
            "governor": sh("cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null"),
            "kernel": platform.release(),
        },
        "affinity": cpus or "unpinned",
        "python": platform.python_version(),
    }


def build_kernel(tinox, workload_dir, out):
    proc = subprocess.run([tinox, "build", "Main.tnx", "-o", out], cwd=workload_dir,
                          capture_output=True, text=True)
    if proc.returncode != 0:
        raise SystemExit(f"build failed in {workload_dir}:\n{proc.stdout}{proc.stderr}")


def run_once(binary, cpus, env):
    """One sample: end-to-end process wall time (ns) and the kernel's own in-process time (ms)."""
    cmd = ([ "taskset", "-c", cpus] if cpus else []) + [binary]
    start = time.perf_counter_ns()
    proc = subprocess.run(cmd, capture_output=True, text=True, env={**os.environ, **env}, timeout=600)
    wall_ns = time.perf_counter_ns() - start
    sample = {"exit": proc.returncode, "end_to_end_ms": wall_ns / 1e6}
    m = CHECKSUM_RE.search(proc.stdout)
    if proc.returncode != 0 or not m:
        sample["error"] = (f"exit {proc.returncode}" if proc.returncode != 0 else "no checksum line") + \
            f": {(proc.stdout + proc.stderr).strip()[-300:]}"
        return sample
    sample["checksum"] = m.group(1)
    sample["in_process_ms"] = float(m.group(2))
    return sample


def cmd_run(args):
    workloads = load_workloads(args.workloads)
    selected = [w for w in workloads if w["kind"] == "kernel" and (not args.only or w["name"] in args.only)]
    env = dict(kv.split("=", 1) for kv in args.env)
    result = {"protocol": PROTOCOL_VERSION, "kind": "run", "label": args.label,
              "meta": machine_metadata(args.tinox, args.cpus),
              "settings": {"warmup": args.warmup, "samples": args.samples, "seed": args.seed,
                           "env": env, "order": "randomized per round"},
              "workloads": {}}
    binaries = {}
    os.makedirs(args.build_dir, exist_ok=True)
    for w in selected:
        wdir = os.path.join(HERE, w["path"])
        binary = os.path.join(args.build_dir, f"{args.label}_{w['name']}")
        build_kernel(args.tinox, wdir, binary)
        binaries[w["name"]] = binary
        result["workloads"][w["name"]] = {
            "input_sha256": input_hash(wdir), "expected_checksum": w["checksum"],
            "metrics": {m: {"direction": "lower", "timing": t} for m, t in
                        (("in_process_ms", "in-process"), ("end_to_end_ms", "end-to-end"))},
            "warmup": [], "samples": []}
    rng = random.Random(args.seed)
    for phase, rounds in (("warmup", args.warmup), ("samples", args.samples)):
        for _ in range(rounds):
            order = list(binaries)
            rng.shuffle(order)
            for name in order:
                sample = run_once(binaries[name], args.cpus, env)
                if "checksum" in sample and sample["checksum"] != result["workloads"][name]["expected_checksum"]:
                    sample["error"] = f"checksum {sample['checksum']} != expected " \
                                      f"{result['workloads'][name]['expected_checksum']}"
                result["workloads"][name][phase].append(sample)
    with open(args.out, "w") as f:
        json.dump(result, f, indent=1)
    print(f"wrote {args.out}")


def cmd_ingest(args):
    """service_latency results: each file is one sample of its steady-phase percentiles."""
    samples = []
    meta = None
    for path in args.files:
        with open(path) as f:
            r = json.load(f)
        if meta is None:
            m = r.get("meta") or {}
            meta = {"toolchain": {"tinox": m.get("tinox_version"), "libgc": m.get("libgc"), "build_mode": "release"},
                    "hardware": {"cpu_model": m.get("cpu_model"), "logical_cores": m.get("logical_cores"),
                                 "kernel": m.get("kernel")},
                    "affinity": {"service": m.get("service_cpus"), "client": m.get("client_cpus")},
                    "git_commit": m.get("git_commit"), "git_dirty": m.get("git_dirty"), "source_meta": m}
        sample = {"source": os.path.basename(path)}
        steady = r.get("steady") or []
        if len(steady) != 1:
            sample["error"] = f"expected one steady route, found {len(steady)}"
        else:
            s = steady[0]
            errors = sum(int(s.get(k, 0)) for k in ("http_error", "timeout", "conn_error"))
            sample.update({"p50_ms": s["p50_ms"], "p99_ms": s["p99_ms"], "inverse_rps": 1.0 / s["rps"],
                           "request_errors": errors})
            if errors:
                sample["error"] = f"{errors} request errors"
        samples.append(sample)
    result = {"protocol": PROTOCOL_VERSION, "kind": "run", "label": args.label, "meta": meta,
              "settings": {"source": "benchmarks/service_latency/run_bench.py"},
              "workloads": {args.workload: {
                  "input_sha256": args.input_sha256, "expected_checksum": None,
                  "metrics": {"p50_ms": {"direction": "lower", "timing": "end-to-end"},
                              "p99_ms": {"direction": "lower", "timing": "end-to-end"},
                              "inverse_rps": {"direction": "lower", "timing": "end-to-end"}},
                  "warmup": [], "samples": samples}}}
    with open(args.out, "w") as f:
        json.dump(result, f, indent=1)
    print(f"wrote {args.out}")


def values(workload, metric):
    return [s[metric] for s in workload["samples"] if "error" not in s and metric in s]


def relative_iqr(xs):
    if len(xs) < 4:
        return float("inf")
    q = statistics.quantiles(xs, n=4)
    return (q[2] - q[0]) / statistics.median(xs)


def load(path):
    with open(path) as f:
        r = json.load(f)
    if r.get("protocol") != PROTOCOL_VERSION:
        raise SystemExit(f"{path}: protocol {r.get('protocol')} != {PROTOCOL_VERSION}")
    return r


def calibrate(runs):
    """Per metric: threshold = max(MIN_THRESHOLD, SPREAD_FACTOR x spread of the run medians), and
    noise limit = NOISE_FACTOR x the worst within-run relative IQR seen in the baseline (a candidate
    noisier than max(noise limit, threshold) is inconclusive)."""
    if len(runs) < 3:
        raise ValueError("calibration needs at least 3 baseline runs")
    out = {}
    for name in runs[0]["workloads"]:
        out[name] = {}
        for metric in runs[0]["workloads"][name]["metrics"]:
            medians, iqrs = [], []
            for r in runs:
                w = r["workloads"].get(name)
                xs = values(w, metric) if w else []
                if len(xs) < MIN_SAMPLES:
                    raise ValueError(f"{name}.{metric}: a baseline run has only {len(xs)} valid samples")
                medians.append(statistics.median(xs))
                iqrs.append(relative_iqr(xs))
            spread = (max(medians) - min(medians)) / statistics.median(medians)
            out[name][metric] = {
                "threshold": round(max(MIN_THRESHOLD, SPREAD_FACTOR * spread), 4),
                "noise_limit": round(NOISE_FACTOR * max(iqrs), 4),
                "baseline_median_spread": round(spread, 4),
                "baseline_medians": medians,
            }
    return {"protocol": PROTOCOL_VERSION, "kind": "thresholds",
            "rule": f"threshold = max({MIN_THRESHOLD}, {SPREAD_FACTOR} x (max-min)/median of baseline run medians); "
                    f"noise_limit = {NOISE_FACTOR} x worst baseline within-run IQR/median; a regression also needs the "
                    f"candidate's first quartile above the baseline's third quartile",
            "baseline_runs": [r.get("label") for r in runs],
            "toolchain": (runs[0].get("meta") or {}).get("toolchain"),
            "metrics": out}


def compare(baseline, candidate, thresholds):
    """Returns (verdict, findings). Verdict precedence: fail > inconclusive > pass."""
    findings = []

    def add(verdict, where, msg):
        findings.append({"verdict": verdict, "where": where, "detail": msg})

    for name, tmetrics in thresholds["metrics"].items():
        b, c = baseline["workloads"].get(name), candidate["workloads"].get(name)
        if b is None or c is None:
            add("inconclusive", name, "workload not measured in " + ("baseline" if b is None else "candidate"))
            continue
        if b["input_sha256"] != c["input_sha256"]:
            add("fail", name, "inputs differ between baseline and candidate")
            continue
        for run, label in ((b, "baseline"), (c, "candidate")):
            failed = [s for s in run["samples"] + run["warmup"] if "error" in s]
            if failed:
                add("fail", name, f"{len(failed)} failed {label} samples, first: {failed[0]['error']}")
        for metric, t in tmetrics.items():
            where = f"{name}.{metric}"
            bx, cx = values(b, metric), values(c, metric)
            if len(bx) < MIN_SAMPLES or len(cx) < MIN_SAMPLES:
                add("inconclusive", where, f"too few valid samples ({len(bx)} baseline, {len(cx)} candidate)")
                continue
            ratio = statistics.median(cx) / statistics.median(bx)
            noise = max(relative_iqr(bx), relative_iqr(cx))
            change = f"median {statistics.median(bx):.3f} -> {statistics.median(cx):.3f} ({ratio - 1:+.1%})"
            separated = statistics.quantiles(cx, n=4)[0] > statistics.quantiles(bx, n=4)[2]
            if ratio > 1 + t["threshold"] and separated:
                add("fail", where, f"regression {change} above threshold {t['threshold']:.1%}")
            elif noise > max(t["noise_limit"], t["threshold"]):
                add("inconclusive", where, f"noise IQR/median {noise:.1%} above "
                    f"{max(t['noise_limit'], t['threshold']):.1%}; {change}")
            elif ratio > 1 + t["threshold"]:
                add("inconclusive", where, f"{change} above threshold but the interquartile ranges overlap")
            else:
                add("pass", where, change)
    verdicts = {f["verdict"] for f in findings}
    verdict = "fail" if "fail" in verdicts else "inconclusive" if "inconclusive" in verdicts or not findings else "pass"
    return verdict, findings


def cmd_calibrate(args):
    out = calibrate([load(p) for p in args.runs])
    with open(args.out, "w") as f:
        json.dump(out, f, indent=1)
    print(f"wrote {args.out}")


def cmd_compare(args):
    verdict, findings = compare(load(args.baseline), load(args.candidate), load(args.thresholds))
    for f in findings:
        print(f"{f['verdict']:>12}  {f['where']}: {f['detail']}")
    print(f"verdict: {verdict}")
    if args.out:
        with open(args.out, "w") as f:
            json.dump({"protocol": PROTOCOL_VERSION, "kind": "comparison", "verdict": verdict,
                       "findings": findings}, f, indent=1)
    return {"pass": 0, "fail": 1, "inconclusive": 2}[verdict]


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--tinox", default=os.path.join(REPO, "target", "release", "tinox"))
    r.add_argument("--workloads", default=os.path.join(HERE, "workloads.json"))
    r.add_argument("--only", action="append")
    r.add_argument("--label", required=True)
    r.add_argument("--warmup", type=int, default=2)
    r.add_argument("--samples", type=int, default=9)
    r.add_argument("--seed", type=int, default=819)
    r.add_argument("--cpus", help="taskset cpu list, e.g. 2")
    r.add_argument("--env", action="append", default=[], metavar="K=V")
    r.add_argument("--build-dir", default=os.path.join(REPO, "target", "protocol"))
    r.add_argument("--out", required=True)
    i = sub.add_parser("ingest")
    i.add_argument("--workload", required=True)
    i.add_argument("--label", required=True)
    i.add_argument("--input-sha256", required=True, help="identifies the service source and load settings")
    i.add_argument("--out", required=True)
    i.add_argument("files", nargs="+")
    c = sub.add_parser("calibrate")
    c.add_argument("--out", required=True)
    c.add_argument("runs", nargs="+")
    k = sub.add_parser("compare")
    k.add_argument("--thresholds", required=True)
    k.add_argument("--out")
    k.add_argument("baseline")
    k.add_argument("candidate")
    args = ap.parse_args(argv)
    if args.cmd == "run":
        cmd_run(args)
    elif args.cmd == "ingest":
        cmd_ingest(args)
    elif args.cmd == "calibrate":
        cmd_calibrate(args)
    else:
        return cmd_compare(args)
    return 0


if __name__ == "__main__":
    sys.exit(main())
