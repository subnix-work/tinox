#!/usr/bin/env python3
"""Executor scheduling and PostgreSQL pool contention (#822).

Starts a disposable PostgreSQL, builds Main.tnx once per pool size and runs the matrix below, each point in a
fresh process pinned to the same CPUs. Every job outcome is kept (results/raw/*.txt.gz). After each database
run the table is compared with the program's own accounting: the row count must equal the completed jobs and
the sum of job ids must equal the completed-id sum, or the run fails.

  python3 run.py --out results            # full matrix, ~6 minutes
  python3 run.py --out /tmp/x --quick     # one rate per series, for a smoke test
"""
import argparse
import collections
import gzip
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import time
import uuid

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
TINOX = REPO / "target/release/tinox"
CPUS = "2-5"
PG_IMAGE = "postgres:16-alpine"
REPEATS = 2
# series name -> (job kind, env, [(mode, workers, pool)], offered rates per second, seconds per point)
SERIES = {
    "cpu": ("cpu", {"WORK": "50000", "QUEUE": "4096"},
            [("spawn", 0, 8), ("executor", 2, 8), ("executor", 4, 8), ("executor", 8, 8), ("executor", 32, 8)],
            [5000, 15000, 25000, 35000, 50000], 2),
    "block": ("block", {"BLOCK_MS": "10", "QUEUE": "4096"},
              [("spawn", 0, 8), ("executor", 8, 8), ("executor", 32, 8), ("executor", 128, 8)],
              [200, 800, 3200, 12800], 2),
    "db": ("db", {"BLOCK_MS": "5", "QUEUE": "4096"},
           [(m, w, p) for p in (2, 8, 32) for m, w in (("spawn", 0), ("executor", 8), ("executor", 32))],
           [200, 800, 2400, 6000], 2),
}
# Overload then recovery: (job kind, env, mode, workers, pool, phases)
RECOVERY = {
    "cpu-recovery": ("cpu", {"WORK": "50000", "QUEUE": "4096"}, [("spawn", 0, 8), ("executor", 4, 8)],
                     "5000:2,50000:2,5000:4"),
    "db-recovery": ("db", {"BLOCK_MS": "5", "QUEUE": "4096"}, [("spawn", 0, 8), ("executor", 32, 8)],
                    "400:2,6000:2,400:4"),
}


def sh(*cmd, **kw):
    return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw).stdout.strip()


def psql(db, query):
    return sh("docker", "exec", db, "psql", "-XAtq", "-v", "ON_ERROR_STOP=1", "-U", "bench", "-c", query)


def build(work, port, pool):
    project = work / f"pool{pool}"
    shutil.copytree(HERE, project, ignore=shutil.ignore_patterns("results", "run.py", "*.md", "__pycache__",
                                                                 ".tinox", "tinox.lock"))
    toml = (project / "tinox.toml").read_text()
    toml = re.sub(r"127\.0\.0\.1:\d+/bench", f"127.0.0.1:{port}/bench", toml)
    toml = re.sub(r"(?m)^pool = \d+$", f"pool = {pool}", toml)
    (project / "tinox.toml").write_text(toml)
    sh(str(TINOX), "install", cwd=project)
    sh(str(TINOX), "build", "Main.tnx", "-o", str(project / "app"), cwd=project)
    return project / "app"


def parse(text):
    jobs = collections.defaultdict(list)
    stats, done = {}, None
    for line in text.splitlines():
        p = line.split()
        if not p:
            continue
        if p[0] == "j":
            jobs[int(p[1])].append((int(p[2]), p[3], int(p[4]), int(p[5])))
        elif p[0] == "s":
            stats[int(p[1])] = dict(kv.split("=") for kv in p[2:])
        elif p[0] == "done":
            done = dict(kv.split("=") for kv in p[1:])
    if done is None:
        raise RuntimeError("no final line:\n" + text[-2000:])
    return jobs, stats, done


def nearest(sorted_values, q):
    return sorted_values[min(len(sorted_values) - 1, int(q * len(sorted_values)))] if sorted_values else None


def phase_summary(rows, seconds):
    status = collections.Counter(r[1] for r in rows)
    delays = sorted(r[2] for r in rows if r[1] == "ok")
    totals = sorted(r[3] for r in rows if r[1] == "ok")
    return {"offered": len(rows), "admitted": len(rows) - status["rejected"], "completed": status["ok"],
            "rejected": status["rejected"], "timed_out": status["expired"],
            "completed_per_s": round(status["ok"] / seconds, 1),
            "delay_p50_ms": nearest(delays, .5), "delay_p99_ms": nearest(delays, .99),
            "delay_max_ms": delays[-1] if delays else None,
            "total_p50_ms": nearest(totals, .5), "total_p99_ms": nearest(totals, .99),
            "total_max_ms": totals[-1] if totals else None}


def recovery_curve(rows, bucket_ms=250):
    """Per bucket of intended submit time: outcomes and the p99 end-to-end time of completed jobs."""
    buckets = collections.defaultdict(list)
    for submit, status, _, total in rows:
        buckets[submit // bucket_ms].append((status, total))
    out = []
    for b in sorted(buckets):
        totals = sorted(t for s, t in buckets[b] if s == "ok")
        out.append({"t_ms": b * bucket_ms, "jobs": len(buckets[b]), "ok": len(totals),
                    "total_p99_ms": nearest(totals, .99)})
    return out


def run_point(binary, db, raw_dir, name, kind, env, mode, workers, phases):
    if kind == "db":
        psql(db, "TRUNCATE work_items RESTART IDENTITY")
    full_env = dict(os.environ, MODE=mode, JOB=kind, WORKERS=str(workers or 1), PHASES=phases,
                    DEADLINE_MS="250", **env)
    started = time.monotonic()
    proc = subprocess.run(["taskset", "-c", CPUS, str(binary)], env=full_env, capture_output=True, text=True,
                          timeout=600)
    wall = time.monotonic() - started
    with gzip.open(raw_dir / f"{name}.txt.gz", "wt") as f:
        f.write(proc.stdout)
        f.write(proc.stderr)
    if proc.returncode != 0:
        raise RuntimeError(f"{name}: exit {proc.returncode}\n{proc.stderr[-2000:]}")
    jobs, stats, done = parse(proc.stdout)
    result = {"name": name, "mode": mode, "workers": workers, "phases": phases, "env": env,
              "process_wall_s": round(wall, 3), "done": done, "stats": stats}
    if kind == "db":
        count, total = psql(db, "SELECT count(*), coalesce(sum(job), 0) FROM work_items").split("|")
        result["db_rows"], result["db_job_sum"] = int(count), int(total)
        if int(count) != int(done["completed"]) or int(total) != int(done["completed_id_sum"]):
            raise RuntimeError(f"{name}: database state {count} rows / sum {total} != completed "
                               f"{done['completed']} / {done['completed_id_sum']}")
    specs = [tuple(map(int, s.split(":"))) for s in phases.split(",")]
    result["phase_results"] = [phase_summary(jobs.get(i, []), secs) | {"rate": rate, "seconds": secs}
                               for i, (rate, secs) in enumerate(specs)]
    if len(specs) > 1:
        result["curve"] = recovery_curve([r for i in sorted(jobs) for r in jobs[i]])
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--quick", action="store_true")
    args = ap.parse_args()
    if args.out.exists():
        raise SystemExit(f"{args.out} exists; choose a fresh directory")
    raw_dir = args.out / "raw"
    raw_dir.mkdir(parents=True)
    db = "tinox-822-" + uuid.uuid4().hex[:8]
    sh("docker", "run", "-d", "--rm", "--name", db, "--cpuset-cpus=8-11", "-e", "POSTGRES_USER=bench",
       "-e", "POSTGRES_PASSWORD=bench", "-p", "127.0.0.1::5432", PG_IMAGE)
    try:
        for _ in range(120):
            if subprocess.run(["docker", "exec", db, "pg_isready", "-U", "bench", "-h", "127.0.0.1"],
                              capture_output=True).returncode == 0:
                break
            time.sleep(0.5)
        time.sleep(1)
        psql(db, "CREATE TABLE work_items (id bigserial PRIMARY KEY, job bigint NOT NULL)")
        port = int(sh("docker", "port", db, "5432/tcp").rsplit(":", 1)[1])
        meta = {"date_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                "git_commit": sh("git", "-C", str(REPO), "rev-parse", "HEAD"),
                "tinox": sh(str(TINOX), "--version"), "postgres": psql(db, "SHOW server_version"),
                "cpu": re.search(r"model name\s+: (.*)", Path("/proc/cpuinfo").read_text())[1],
                "kernel": platform.release(), "app_cpus": CPUS, "db_cpus": "8-11", "repeats": REPEATS,
                "deadline_ms": 250, "quick": args.quick}
        results = []
        with tempfile.TemporaryDirectory() as tmp:
            binaries = {p: build(Path(tmp), port, p) for p in (2, 8, 32)}
            for rep in range(1, REPEATS + 1):
                for series, (kind, env, configs, rates, secs) in SERIES.items():
                    for mode, workers, pool in configs:
                        for rate in (rates[-2:-1] if args.quick else rates):
                            name = f"{series}-{mode}{workers or ''}-pool{pool}-{rate}-r{rep}"
                            print(name, flush=True)
                            r = run_point(binaries[pool], db, raw_dir, name, kind, env, mode, workers,
                                          f"{rate}:{secs}")
                            results.append(r | {"series": series, "pool": pool, "rate": rate, "repeat": rep})
                for series, (kind, env, configs, phases) in RECOVERY.items():
                    for mode, workers, pool in configs:
                        name = f"{series}-{mode}{workers or ''}-pool{pool}-r{rep}"
                        print(name, flush=True)
                        r = run_point(binaries[pool], db, raw_dir, name, kind, env, mode, workers, phases)
                        results.append(r | {"series": series, "pool": pool, "repeat": rep})
        (args.out / "summary.json").write_text(json.dumps({"meta": meta, "results": results}, indent=1) + "\n")
        print("wrote", args.out / "summary.json")
    finally:
        subprocess.run(["docker", "rm", "-f", db], capture_output=True)


if __name__ == "__main__":
    main()
