#!/usr/bin/env python3
"""JSON and string processing benchmark with an independent oracle (#820).

Generates deterministic inputs (empty, small, large; multilingual text, escapes, empty strings), builds
Main.tnx once per collector and runs every operation in its own process. Every process's result is
checked against Python's json module and str/bytes semantics before any timing is kept.

    python3 benchmarks/json_string/run.py run --out results.json      # ~4 minutes
    python3 benchmarks/json_string/run.py profile --out-dir profiles  # callgrind, ~2 minutes
    python3 benchmarks/json_string/run.py report results.json
"""
import argparse
import hashlib
import json
import math
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OPS = ["serialize", "deserialize", "parse", "concat", "join", "utf8"]
COLLECTORS = ["tinox", "boehm"]
SIZES = {"empty": 0, "small": 1, "large": 2000}

# Text pools: ASCII, Latin with diacritics, Greek, Cyrillic, CJK, Arabic (RTL), Hindi, emoji
# (including a ZWJ sequence and a flag), a combining mark, JSON escapes and control characters.
TEXT = [
    "", "plain ascii", "Zoë Ångström", "Straße Œuvre façade", "Ελληνικά κείμενο", "Привет, мир",
    "日本語のテキスト", "中文字符", "한국어", "مرحبا بالعالم", "नमस्ते दुनिया", "😀 👍🏽",
    "👩‍💻 team 🇩🇪", "é combining", "quote \" and backslash \\", "tab\tnew\nline\r",
    "ctrl \u0001\u001f end", "slash / and <html>", "  line separator  ",
]


def make_catalog(orders, seed=820):
    rng = random.Random(seed)
    out = []
    for i in range(orders):
        lines = [{"sku": f"SKU-{rng.randrange(100000):05d}" + rng.choice(["", "-ä", "-日"]),
                  "qty": rng.randrange(1, 50),
                  "price": rng.randrange(1, 100000) / 100}
                 for _ in range(rng.randrange(0, 6))]
        total = round(sum(line["qty"] * line["price"] for line in lines), 2)
        out.append({"id": 1000 + i, "customer": rng.choice(TEXT) + f" #{i}" if i % 7 else rng.choice(TEXT),
                    "note": " ".join(rng.choice(TEXT) for _ in range(rng.randrange(0, 4))),
                    "total": float(total), "paid": rng.random() < 0.5, "lines": lines})
    if orders == 1:
        # The small input carries every pool entry so it covers all scripts and escapes by itself.
        out[0]["note"] = "|".join(TEXT)
    return {"orders": out}


def write_inputs(directory):
    paths = {}
    for size, orders in SIZES.items():
        path = directory / f"{size}.json"
        # ensure_ascii=False keeps multilingual text as raw UTF-8; escapes remain for quotes and controls.
        path.write_text(json.dumps(make_catalog(orders), ensure_ascii=False, separators=(",", ":")),
                        encoding="utf-8")
        paths[size] = path
    return paths


# ---------------------------------------------------------------- independent oracle

def utf8_len(s):
    return len(s.encode("utf-8"))


def walk(v):
    if isinstance(v, dict):
        return 1 + sum(utf8_len(k) + walk(x) for k, x in v.items())
    if isinstance(v, list):
        return 1 + sum(walk(x) for x in v)
    if isinstance(v, str):
        return 1 + utf8_len(v)
    if isinstance(v, bool):
        return 3 if v else 2
    if isinstance(v, int):
        return 1 + v
    return 1


def catalog_sum(c):
    return sum(o["id"] + utf8_len(o["customer"]) + utf8_len(o["note"]) + (1 if o["paid"] else 0)
               + sum(line["qty"] + utf8_len(line["sku"]) for line in o["lines"]) for o in c["orders"])


def report(c):
    return "".join(f"{o['id']};{o['customer']};{o['note']};{len(o['lines'])}\n" for o in c["orders"])


def all_text(c):
    return "".join(o["customer"] + o["note"] + "".join(line["sku"] for line in o["lines"]) for o in c["orders"])


def same_json(a, b):
    """Structural equality; numbers compare by value (12.0 == 12), floats to 1e-12 relative."""
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(same_json(a[k], b[k]) for k in a)
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(same_json(x, y) for x, y in zip(a, b))
    if isinstance(a, bool) or isinstance(b, bool):
        return a is b
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return math.isclose(a, b, rel_tol=1e-12, abs_tol=0)
    return type(a) is type(b) and a == b


def expected(op, catalog):
    if op == "deserialize":
        return str(catalog_sum(catalog))
    if op == "parse":
        return str(walk(catalog))
    if op in ("concat", "join"):
        return report(catalog)
    if op == "utf8":
        t = all_text(catalog)
        return f"{utf8_len(t)} {len(t)} {sum(map(ord, t))} {len(t)}"
    raise ValueError(op)


def check(op, catalog, produced: bytes):
    """Returns None when the program's result agrees with the oracle, otherwise a reason."""
    try:
        text = produced.decode("utf-8")
    except UnicodeDecodeError as e:
        return f"output is not UTF-8: {e}"
    if op == "serialize":
        try:
            parsed = json.loads(text)  # strict: raw control characters are rejected
        except ValueError as e:
            return f"output is not valid JSON: {e}"
        return None if same_json(parsed, catalog) else "serialized JSON differs from the input"
    want = expected(op, catalog)
    return None if text == want else f"expected {want[:80]!r}, got {text[:80]!r}"


# ---------------------------------------------------------------- execution

def build(compiler, collector, out):
    env = dict(os.environ, TINOX_GC=collector)
    env.pop("TINOX_CFLAGS", None)
    subprocess.run([compiler, "install"], cwd=HERE, env=env, check=True, stdout=subprocess.DEVNULL)
    subprocess.run([compiler, "build", "--force", "Main.tnx", "-o", out], cwd=HERE, env=env, check=True,
                   stdout=subprocess.DEVNULL)
    return hashlib.sha256(Path(out).read_bytes()).hexdigest()


class Runner:
    """Runs one process. Peak RSS comes from the program's own VmHWM: a forked child's ru_maxrss
    would include the Python parent's pages it shared before exec."""

    def __init__(self, exe):
        self.exe = exe

    def run(self, op, input_path, out_path, rounds, round_ms):
        env = dict(os.environ, BENCH_OP=op, BENCH_INPUT=str(input_path), BENCH_OUT=str(out_path),
                   BENCH_ROUNDS=str(rounds), BENCH_ROUND_MS=str(round_ms))
        r, w = os.pipe()
        e_r, e_w = os.pipe()
        pid = os.fork()
        if pid == 0:
            os.dup2(w, 1)
            os.dup2(e_w, 2)
            os.close(r)
            os.close(e_r)
            os.execve(self.exe, [self.exe], env)
        os.close(w)
        os.close(e_w)
        with os.fdopen(r, "rb") as out, os.fdopen(e_r, "rb") as err:
            stdout = out.read()
            stderr = err.read()
        _, status = os.waitpid(pid, 0)
        code = os.waitstatus_to_exitcode(status)
        if code != 0:
            raise RuntimeError(f"{op}: exit {code}: {stderr.decode(errors='replace')[-400:]}")
        rows, rss = [], {}
        for line in stdout.decode().splitlines():
            parts = line.split()
            if parts and parts[0] == "round":
                n, ms, alloc, gcs, size = map(int, parts[1:])
                rows.append({"iterations": n, "ms": ms, "allocated": alloc, "collections": gcs,
                             "result_bytes": size})
            elif parts and parts[0].startswith("rss_"):
                rss[parts[0]] = int(parts[1])
        return rows, rss


def cmd_run(args):
    compiler = Path(args.compiler).resolve()
    work = Path(tempfile.mkdtemp(prefix="json-string-"))
    try:
        inputs = write_inputs(work)
        catalogs = {s: json.loads(p.read_text(encoding="utf-8")) for s, p in inputs.items()}
        meta = {"compiler": subprocess.check_output([compiler, "--version"], text=True).strip(),
                "commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
                "machine": platform.processor() or platform.machine(), "kernel": platform.release(),
                "cpu": cpu_model(), "processes": args.processes, "rounds": args.rounds,
                "round_ms": args.round_ms, "inputs": {s: {"bytes": p.stat().st_size,
                                                         "sha256": hashlib.sha256(p.read_bytes()).hexdigest()}
                                                     for s, p in inputs.items()}}
        exes = {}
        meta["binaries"] = {}
        for collector in COLLECTORS:
            exe = work / f"bench-{collector}"
            meta["binaries"][collector] = build(compiler, collector, exe)
            exes[collector] = Runner(str(exe))
        samples = []
        validation = []
        out_path = work / "out"
        # Correctness first: every operation on every input, both collectors, including empty input.
        for collector in COLLECTORS:
            for op in OPS:
                for size in SIZES:
                    exes[collector].run(op, inputs[size], out_path, 1, 5)
                    problem = check(op, catalogs[size], out_path.read_bytes())
                    validation.append({"collector": collector, "op": op, "size": size, "ok": problem is None,
                                       "problem": problem})
                    if problem:
                        print(f"ORACLE MISMATCH {collector} {op} {size}: {problem}", file=sys.stderr)
        # Timing: interleave collectors and operations so drift spreads over all cells.
        for proc_index in range(args.processes):
            for size in ("small", "large"):
                for op in OPS:
                    for collector in (COLLECTORS if proc_index % 2 == 0 else COLLECTORS[::-1]):
                        rows, rss = exes[collector].run(op, inputs[size], out_path, args.rounds, args.round_ms)
                        problem = check(op, catalogs[size], out_path.read_bytes())
                        samples.append({"collector": collector, "op": op, "size": size, "process": proc_index,
                                        "setup_rss_kib": rss["rss_setup"], "peak_rss_kib": rss["rss_peak"],
                                        "oracle_ok": problem is None, "rounds": rows})
                        print(f"{proc_index} {size} {op} {collector}", file=sys.stderr)
        result = {"meta": meta, "validation": validation, "samples": samples}
        Path(args.out).write_text(json.dumps(result, indent=1))
        bad = [v for v in validation if not v["ok"]] + [s for s in samples if not s["oracle_ok"]]
        print(f"wrote {args.out}; oracle mismatches: {len(bad)}")
        return 1 if bad else 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


def cpu_model():
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.machine()


def cmd_profile(args):
    """Callgrind of each operation on the large input, only inside Main_once (setup excluded)."""
    compiler = Path(args.compiler).resolve()
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="json-string-prof-"))
    try:
        inputs = write_inputs(work)
        for collector in COLLECTORS:
            exe = work / f"bench-{collector}"
            build(compiler, collector, exe)
            for op in OPS:
                raw = work / f"callgrind.{collector}.{op}"
                env = dict(os.environ, BENCH_OP=op, BENCH_INPUT=str(inputs["large"]), BENCH_OUT=str(work / "out"),
                           BENCH_ROUNDS="1", BENCH_ROUND_MS="1")
                subprocess.run(["valgrind", "--tool=callgrind", f"--callgrind-out-file={raw}",
                                "--toggle-collect=Main_once", str(exe)], env=env, check=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                text = subprocess.check_output(["callgrind_annotate", "--threshold=99", str(raw)], text=True)
                (out_dir / f"{collector}-{op}.txt").write_text(trim_annotate(text, args.top))
                print(f"profile {collector} {op}", file=sys.stderr)
    finally:
        shutil.rmtree(work, ignore_errors=True)


def trim_annotate(text, top):
    """Program total plus the first `top` function rows (exclusive instruction counts)."""
    out, rows, in_table = [], 0, False
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped or set(stripped) == {"-"}:
            continue
        if "PROGRAM TOTALS" in line:
            out.append(line)
        elif "file:function" in line:
            in_table = True
            out.append(line)
        elif in_table:
            rows += 1
            if rows > top:
                break
            out.append(line.replace(str(Path(tempfile.gettempdir())), "<tmp>").replace(str(Path.home()), "~"))
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------- report

def quartiles(values):
    if len(values) < 2:
        return values[0], values[0], values[0]
    q = statistics.quantiles(values, n=4, method="inclusive")
    return q[0], statistics.median(values), q[2]


def summarize(samples):
    cells = {}
    for s in samples:
        cells.setdefault((s["op"], s["size"], s["collector"]), []).append(s)
    rows = []
    for (op, size, collector), group in sorted(cells.items(), key=lambda kv: (OPS.index(kv[0][0]), kv[0][1] != "small", kv[0][2])):
        per_round_ns = [r["ms"] * 1e6 / r["iterations"] for s in group for r in s["rounds"]]
        per_proc = [statistics.median(r["ms"] * 1e6 / r["iterations"] for r in s["rounds"]) for s in group]
        alloc = [r["allocated"] / r["iterations"] for s in group for r in s["rounds"]]
        gcs = [r["collections"] * 1000 / r["iterations"] for s in group for r in s["rounds"]]
        rss = [s["peak_rss_kib"] for s in group]
        growth = [s["peak_rss_kib"] - s["setup_rss_kib"] for s in group]
        q1, med, q3 = quartiles(per_round_ns)
        rows.append({"op": op, "size": size, "collector": collector, "ns_median": med, "ns_q1": q1, "ns_q3": q3,
                     "ns_min": min(per_round_ns), "ns_max": max(per_round_ns),
                     "cv_process_medians": statistics.pstdev(per_proc) / statistics.mean(per_proc),
                     "alloc_per_op": statistics.median(alloc), "gcs_per_1000": statistics.median(gcs),
                     "rss_median_kib": statistics.median(rss), "rss_max_kib": max(rss),
                     "rss_growth_kib": statistics.median(growth),
                     "rounds": len(per_round_ns), "processes": len(group),
                     "result_bytes": group[0]["rounds"][0]["result_bytes"] / group[0]["rounds"][0]["iterations"]})
    return rows


def fmt_ns(ns):
    if ns >= 1e6:
        return f"{ns / 1e6:,.2f} ms"
    if ns >= 1e3:
        return f"{ns / 1e3:,.1f} µs"
    return f"{ns:,.0f} ns"


def cmd_report(args):
    data = json.loads(Path(args.results).read_text())
    rows = summarize(data["samples"])
    ok = sum(v["ok"] for v in data["validation"]) + sum(s["oracle_ok"] for s in data["samples"])
    total = len(data["validation"]) + len(data["samples"])
    print(f"Oracle agreement: {ok} of {total} checks ({len(data['validation'])} validation runs over empty, "
          f"small and large input plus every timed process).\n")
    print("| Operation | Input | Collector | Time per op, median (IQR) | min–max | CV of process medians "
          "| Allocated per op | Collections per 1000 ops | Peak RSS, median (max) | RSS growth while timed |")
    print("|---|---|---|---|---|---|---|---|---|---|")
    for r in rows:
        print(f"| {r['op']} | {r['size']} | {r['collector']} | {fmt_ns(r['ns_median'])} "
              f"({fmt_ns(r['ns_q1'])}–{fmt_ns(r['ns_q3'])}) | {fmt_ns(r['ns_min'])}–{fmt_ns(r['ns_max'])} "
              f"| {r['cv_process_medians'] * 100:.1f}% | {r['alloc_per_op']:,.0f} B | {r['gcs_per_1000']:,.2f} "
              f"| {r['rss_median_kib'] / 1024:,.1f} MiB ({r['rss_max_kib'] / 1024:,.1f}) "
              f"| {r['rss_growth_kib'] / 1024:,.1f} MiB |")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run")
    run.add_argument("--compiler", default=str(ROOT / "target/release/tinox"))
    run.add_argument("--out", required=True)
    run.add_argument("--processes", type=int, default=5)
    run.add_argument("--rounds", type=int, default=5)
    run.add_argument("--round-ms", type=int, default=200)
    prof = sub.add_parser("profile")
    prof.add_argument("--compiler", default=str(ROOT / "target/release/tinox"))
    prof.add_argument("--out-dir", required=True)
    prof.add_argument("--top", type=int, default=20)
    rep = sub.add_parser("report")
    rep.add_argument("results")
    args = parser.parse_args()
    return {"run": cmd_run, "profile": cmd_profile, "report": cmd_report}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())
