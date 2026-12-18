#!/usr/bin/env python3
"""Run the gc_stress workloads under both collectors and report medians.

Usage: run.py [--tinox target/release/tinox] [--runs 5] [--cpus 0-7] [--out results.json]
       run.py --suite memory --mem-limit none 1G 512M [--baseline baseline-797.json]
Each (workload, memory limit, collector) is measured in fresh processes, alternating collector
order per run. Wall time, mutator stalls, collector pauses, live bytes and the GC count come from
the program; CPU seconds and peak RSS are read from the kernel (wait4 rusage) so they include
collector threads and allocator metadata. README.md lists the source of every field.
A memory limit runs the program in a transient systemd user scope (cgroup v2 memory.max, swap
off); the program reports the memory.max it sees and a run whose limit did not apply fails.
Failed runs (timeout, OOM kill, checksum mismatch, limit mismatch) stay in the output.
"""
import argparse, json, os, re, statistics, subprocess, sys, tempfile, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
# name -> (workload, scale, threads)
CASES = {
    "churn": ("churn", 20_000_000, 1),
    "trees": ("trees", 400, 1),
    "liveheap-2M": ("liveheap", 10_000_000, 1),
    "mapchurn": ("mapchurn", 10_000_000, 1),
    "bigblocks": ("bigblocks", 200_000, 1),
    "fragment": ("fragment", 200_000, 1),
    "shuffled": ("shuffled", 40, 1),
    "threads-1": ("threads", 20_000_000, 1),
    "threads-2": ("threads", 20_000_000, 2),
    "threads-4": ("threads", 20_000_000, 4),
    "threads-8": ("threads", 20_000_000, 8),
    "threads-16": ("threads", 20_000_000, 16),
}
# #797: long-lived shuffled heap, high churn, fragmentation and the 2M-object live heap.
SUITES = {"memory": ["shuffled", "churn", "fragment", "liveheap-2M"]}
# Medians compared with the baseline; growth beyond the threshold is flagged.
GROWTH_KEYS = ["rss_mib", "rss_post_kib", "live_bytes", "pause_max_us", "wall_ms"]


def build(tinox, gc, out):
    env = dict(os.environ, TINOX_GC=gc)
    subprocess.run([tinox, "build", str(HERE / "Main.tnx"), "--release", "-o", str(out)], check=True,
                   env=env, stdout=subprocess.DEVNULL)
    libs = subprocess.check_output(["ldd", str(out)], text=True)
    if ("libgc.so" in libs) != (gc == "boehm"):
        sys.exit(f"{gc}: wrong collector linked\n{libs}")


def run_once(exe, case, cpus, timeout):
    workload, scale, threads = CASES[case]
    env = dict(os.environ, WORKLOAD=workload, SCALE=str(scale), THREADS=str(threads))
    cmd = ["taskset", "-c", cpus, str(exe)] if cpus else [str(exe)]
    t = time.monotonic()
    proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        out, err = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.communicate()
        return {"error": "timeout"}
    _, status, ru = os.wait4(proc.pid, 0) if False else (None, proc.returncode, None)
    elapsed = time.monotonic() - t
    if proc.returncode != 0:
        return {"error": f"exit {proc.returncode}: {err[-300:]}"}
    fields = dict(re.findall(r"(\w+)=(\S+)", out.strip().splitlines()[-1]))
    return {"elapsed_s": elapsed, **{k: int(v) for k, v in fields.items() if v.lstrip('-').isdigit()}}


def limit_bytes(limit):
    """'512M' -> 536870912; 'none' -> None."""
    if limit == "none":
        return None
    m = re.fullmatch(r"(\d+)([KMG]?)", limit)
    if not m:
        sys.exit(f"invalid --mem-limit {limit!r} (use none, or a size like 512M)")
    return int(m.group(1)) * {"": 1, "K": 1 << 10, "M": 1 << 20, "G": 1 << 30}[m.group(2)]


def rusage_run(exe, case, cpus, timeout, limit="none", seed=None):
    """Like run_once but gets CPU and peak RSS from RUSAGE_CHILDREN via a tiny wrapper."""
    workload, scale, threads = CASES[case]
    env = dict(os.environ, WORKLOAD=workload, SCALE=str(scale), THREADS=str(threads))
    if seed is not None:
        env["SEED"] = str(seed)
    cmd = (["taskset", "-c", cpus] if cpus else []) + [str(exe)]
    want = limit_bytes(limit)
    if want is not None:
        # --scope execs the command, so RUSAGE_CHILDREN still describes the program itself.
        cmd = ["systemd-run", "--user", "--scope", "--quiet", f"-pMemoryMax={want}",
               "-pMemorySwapMax=0", "-EWORKLOAD", "-ESCALE", "-ETHREADS"] + \
              (["-ESEED"] if seed is not None else []) + cmd
    wrapper = ("import os,sys,json,resource,subprocess;"
               "p=subprocess.run(sys.argv[1:],capture_output=True,text=True);"
               "r=resource.getrusage(resource.RUSAGE_CHILDREN);"
               "print(json.dumps({'rc':p.returncode,'out':p.stdout,'err':p.stderr[-300:],"
               "'cpu':r.ru_utime+r.ru_stime,'rss_kib':r.ru_maxrss}))")
    base = {"limit": limit, "seed": seed}
    try:
        p = subprocess.run([sys.executable, "-c", wrapper] + cmd, env=env, capture_output=True,
                           text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return {**base, "error": "timeout"}
    r = json.loads(p.stdout)
    usage = {"cpu_s": round(r["cpu"], 2), "rss_mib": round(r["rss_kib"] / 1024, 1)}
    if r["rc"] != 0:
        # systemd's OOM handling kills the scope with SIGKILL; 128+9 when a shell reports it.
        why = "killed (SIGKILL, OOM at the memory limit?)" if r["rc"] in (-9, 137) else f"exit {r['rc']}"
        return {**base, **usage, "error": f"{why}: {r['err']}"}
    fields = dict(re.findall(r"(\w+)=(\S+)", r["out"].strip().splitlines()[-1]))
    out = {**base, **usage, **{k: int(v) for k, v in fields.items() if v.lstrip('-').isdigit()}}
    seen = fields.get("cg_memory_max")
    if seen is not None:
        out["cg_memory_max"] = seen
        if want is not None and seen != str(want):
            out["error"] = f"memory limit not applied: asked {want}, cgroup memory.max {seen}"
    if out.get("alloc_bytes") is not None and out.get("wall_ms"):
        out["alloc_mib_per_s"] = round(out["alloc_bytes"] / (1 << 20) / (out["wall_ms"] / 1000), 1)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tinox", default=str(REPO / "target/release/tinox"))
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--cpus", default="0-15", help="taskset list for the workload, '' = no pinning")
    ap.add_argument("--cases", nargs="*", default=None)
    ap.add_argument("--suite", choices=sorted(SUITES), help="named case list (overrides --cases)")
    ap.add_argument("--mem-limit", nargs="*", default=["none"],
                    help="cgroup memory limits to run each case under, e.g. none 1G 512M")
    ap.add_argument("--seed", type=int, default=None, help="SEED for seeded workloads (default: "
                    "each workload's fixed seed)")
    ap.add_argument("--scale", type=float, default=1.0, help="multiply workload sizes (smoke runs)")
    ap.add_argument("--timeout", type=int, default=900)
    ap.add_argument("--out", default="/tmp/gc_stress.json")
    ap.add_argument("--baseline", help="JSON of medians to flag growth against")
    ap.add_argument("--growth", type=float, default=0.25, help="flag medians above baseline*(1+x)")
    ap.add_argument("--write-baseline", help="write this run's medians as a baseline")
    ap.add_argument("--report", help="evaluate a results JSON from an earlier run instead of "
                    "measuring (table, --baseline, --write-baseline)")
    a = ap.parse_args()
    if a.report:
        return finish(json.loads(Path(a.report).read_text()), a)
    cases = SUITES[a.suite] if a.suite else (a.cases or list(CASES))
    for limit in a.mem_limit:
        limit_bytes(limit)
    if a.write_baseline and (a.runs < 5 or a.scale != 1.0):
        sys.exit("--write-baseline needs at least 5 runs at --scale 1")
    for k, (w, s, t) in list(CASES.items()):
        CASES[k] = (w, max(1, int(s * a.scale)), t)
    tmp = Path(tempfile.mkdtemp(prefix="gcstress-"))
    exes = {}
    for gc in ("tinox", "boehm"):
        exes[gc] = tmp / f"stress-{gc}"
        build(a.tinox, gc, exes[gc])
    configs = [config_name(c, l) for c in cases for l in a.mem_limit]
    results = {c: {"tinox": [], "boehm": []} for c in configs}
    for run in range(a.runs):
        order = ["tinox", "boehm"] if run % 2 == 0 else ["boehm", "tinox"]
        for case in cases:
            for limit in a.mem_limit:
                name = config_name(case, limit)
                checks = {}
                for gc in order:
                    r = rusage_run(exes[gc], case, a.cpus, a.timeout, limit, a.seed)
                    results[name][gc].append(r)
                    checks[gc] = r.get("check")
                    print(f"run {run} {name:20} {gc:6} {r}", flush=True)
                if None not in checks.values() and checks["tinox"] != checks["boehm"]:
                    print(f"!! CHECKSUM MISMATCH {name}: {checks}", flush=True)
                    for gc in order:
                        results[name][gc][-1]["error"] = f"checksum mismatch {checks}"
    doc = {"cpus": a.cpus, "runs": a.runs, "seed": a.seed, "mem_limits": a.mem_limit,
           "scale": a.scale, "latency": "ceil-us-log2-interval-v2", "results": results}
    finish(doc, a, out=a.out)


def summary(results, reduce):
    return {name: {gc: {k: reduce(per[gc], k) for k in GROWTH_KEYS} for gc in per}
            for name, per in results.items()}


def worst(rs, k):
    v = [r[k] for r in ok_runs(rs) if k in r]
    return max(v) if v else None


def finish(doc, a, out=None):
    """Table, failure count, baseline comparison and baseline writing for one results document."""
    results = doc["results"]
    flags = growth_flags(summary(results, med), a.baseline, a.growth) if a.baseline else []
    failed = sum(1 for per in results.values() for rs in per.values() for r in rs if "error" in r)
    doc = {**doc, "failed_runs": failed, "growth_flags": flags}
    if out:
        Path(out).write_text(json.dumps(doc, indent=1))
    if a.write_baseline:
        if doc["runs"] < 5 or doc.get("scale", 1.0) != 1.0:
            sys.exit("--write-baseline needs at least 5 runs at --scale 1")
        Path(a.write_baseline).write_text(json.dumps(
            {"runs": doc["runs"], "cpus": doc["cpus"], "seed": doc["seed"],
             "mem_limits": doc.get("mem_limits"), "medians": summary(results, med),
             "worst": summary(results, worst), "explained": {}}, indent=1) + "\n")
    print(table(results))
    print(f"\nfailed runs: {failed}")
    for f in flags:
        print(f"!! {f}")
    if flags:
        sys.exit(1)


def config_name(case, limit):
    return case if limit == "none" else f"{case}@{limit}"


def ok_runs(rs):
    return [r for r in rs if "error" not in r]


def growth_flags(medians, baseline_path, growth):
    """Medians above baseline*(1+growth) and above the worst baseline run, unless the baseline
    file explains that key. The worst run absorbs noise the baseline already showed (Boehm's
    maximum pause varies 2-3x between identical runs)."""
    base = json.loads(Path(baseline_path).read_text())
    explained = base.get("explained", {})
    flags = []
    for name, per in medians.items():
        for gc, values in per.items():
            for key, now in values.items():
                then = base["medians"].get(name, {}).get(gc, {}).get(key)
                seen = base.get("worst", {}).get(name, {}).get(gc, {}).get(key) or 0
                if now is None or not then or now <= max(then * (1 + growth), seen):
                    continue
                tag = f"{name}/{gc}/{key}"
                if tag in explained:
                    print(f"growth {tag}: {then:g} -> {now:g} (explained: {explained[tag]})")
                else:
                    flags.append(f"unexplained growth {tag}: {then:g} -> {now:g} "
                                 f"(+{(now / then - 1) * 100:.0f}%, threshold +{growth * 100:.0f}%)")
    return flags


def med(rs, k):
    v = [r[k] for r in ok_runs(rs) if k in r]
    return statistics.median(v) if v else None


def table(results):
    rows = ["| Workload | Metric | Tinox | Boehm | Tinox / Boehm |", "|---|---|---:|---:|---:|"]
    for case, per in results.items():
        failed = [sum("error" in r for r in per[gc]) for gc in ("tinox", "boehm")]
        if any(failed):
            rows.append(f"| {case} | failed runs | {failed[0]} | {failed[1]} | n/a |")
        for prefix, label in [("lat_p99", "p99 stall interval µs"),
                              ("pause_p50", "p50 pause interval µs"),
                              ("pause_p99", "p99 pause interval µs")]:
            bounds = [(med(per[gc], f"{prefix}_lo_us"), med(per[gc], f"{prefix}_hi_us"))
                      for gc in ("tinox", "boehm")]
            if all(lo is not None and hi is not None for lo, hi in bounds):
                tinox, boehm = (f"[{lo:g}, {hi:g}]" for lo, hi in bounds)
                rows.append(f"| {case} | {label} | {tinox} | {boehm} | n/a |")
        for key, label in [("wall_ms", "wall ms"), ("cpu_s", "CPU s"), ("rss_mib", "peak RSS MiB"),
                           ("rss_post_kib", "RSS after collection KiB"),
                           ("live_bytes", "live bytes after collection"),
                           ("alloc_mib_per_s", "allocation MiB/s"),
                           ("lat_max_us", "max stall µs"), ("pause_max_us", "max pause µs"),
                           ("pause_worst_us", "max pause µs, worst run"),
                           ("collections", "collections")]:
            if key == "pause_worst_us":
                t, b = worst(per["tinox"], "pause_max_us"), worst(per["boehm"], "pause_max_us")
            else:
                t, b = med(per["tinox"], key), med(per["boehm"], key)
            if t is None or b is None:
                continue
            ratio = f"{t / b:.2f}" if b else "n/a"
            rows.append(f"| {case} | {label} | {t:g} | {b:g} | {ratio} |")
    return "\n".join(rows)


if __name__ == "__main__":
    main()
