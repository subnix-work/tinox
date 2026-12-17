#!/usr/bin/env python3
"""Markdown tables from a run.py summary.json (#822). Both repetitions are shown as a range lo–hi."""
import json
import sys
from pathlib import Path


def rng(values):
    values = [v for v in values if v is not None]
    if not values:
        return "–"
    lo, hi = min(values), max(values)
    fmt = (lambda x: f"{x:,.0f}") if all(isinstance(v, (int, float)) for v in values) else str
    return fmt(lo) if lo == hi else f"{fmt(lo)}–{fmt(hi)}"


def config(r):
    return "spawn" if r["mode"] == "spawn" else f"executor {r['workers']}"


def sweep(results, series):
    rows = {}
    for r in results:
        if r.get("series") == series and "rate" in r:
            rows.setdefault((config(r), r["pool"], r["rate"]), []).append(r)
    head = "| Config | Pool | Offered/s | Completed per offered s | Rejected | Timed out | Start delay p99 ms | End-to-end p99 ms | Longest pool wait ms |"
    lines = [head, "|" + "---|" * 9]
    for (cfg, pool, rate), rs in rows.items():
        ps = [r["phase_results"][0] for r in rs]
        last = [r["stats"][str(len(r["phase_results"]))] for r in rs]
        wait = [int(s["pool_wait_max_us"]) // 1000 for s in last if "pool_wait_max_us" in s] if series == "db" else []
        lines.append(f"| {cfg} | {pool if series == 'db' else '–'} | {rate:,} | {rng([p['completed_per_s'] for p in ps])} | "
                     f"{rng([p['rejected'] for p in ps])} | {rng([p['timed_out'] for p in ps])} | "
                     f"{rng([p['delay_p99_ms'] for p in ps])} | {rng([p['total_p99_ms'] for p in ps])} | {rng(wait)} |")
    return "\n".join(lines)


def recovery(results):
    lines = ["| Series | Config | Overload: completed / rejected / timed out | Recovery phase end-to-end p99 ms | "
             "Recovery-phase p99 by 250 ms bucket (first / last) | Time until bucket p99 < 50 ms |", "|" + "---|" * 6]
    for r in results:
        if "curve" not in r:
            continue
        over, rec = r["phase_results"][1], r["phase_results"][2]
        start = sum(p["seconds"] for p in r["phase_results"][:2]) * 1000
        buckets = [c for c in r["curve"] if c["t_ms"] >= start]
        settled = next((c["t_ms"] - start for c in buckets if (c["total_p99_ms"] or 0) < 50), None)
        lines.append(f"| {r['series']} r{r['repeat']} | {config(r)} | {over['completed']:,} / {over['rejected']:,} / "
                     f"{over['timed_out']:,} | {rec['total_p99_ms']} | {buckets[0]['total_p99_ms']} / "
                     f"{buckets[-1]['total_p99_ms']} | {'not within the phase' if settled is None else f'{settled} ms'} |")
    return "\n".join(lines)


if __name__ == "__main__":
    data = json.loads(Path(sys.argv[1] if len(sys.argv) > 1 else "results/summary.json").read_text())
    for series in ("cpu", "block", "db"):
        print(f"### {series}\n\n{sweep(data['results'], series)}\n")
    print(f"### Overload and recovery\n\n{recovery(data['results'])}")
