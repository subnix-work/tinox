#!/usr/bin/env python3
"""Regenerate the per-phase metrics and compare the highest passing offered rates."""
import argparse
import collections
import csv
import gzip
import json
import math
from pathlib import Path
import statistics
import io

from run import RATES, PILOT, PEAK, LEGACY_STACKS, schedule


def percentile(sorted_us, fraction):
    # Require at least ten expected observations beyond a tail percentile.
    if len(sorted_us) < round(10 / (1 - fraction)):
        return None
    return sorted_us[math.ceil(fraction * len(sorted_us)) - 1] / 1000


def summarize(root, row):
    if "failure" in row:
        raise ValueError(f"Incomplete run {row}")
    latencies = []
    errors = collections.Counter()
    with gzip.open(root / row["file"], "rt") as source:
        for line in source:
            us, status = map(int, line.split(","))
            if us < 0:
                raise ValueError("Negative duration")
            if status == 0:
                latencies.append(us)
            else:
                errors[status] += 1
    total = row["seconds"] * row["rate"]
    if len(latencies) + errors.total() != total or row["elapsed_us"] < row["seconds"] * 1_000_000:
        raise ValueError(f"Invalid request accounting in {row['file']}")
    latencies.sort()
    percentiles = {label: percentile(latencies, q) for label, q in
                   [("p50_ms", .5), ("p95_ms", .95), ("p99_ms", .99), ("p999_ms", .999)]}
    p99 = percentiles["p99_ms"]
    return {**row, "offered": total, "ok": len(latencies),
            "ok_per_s": round(len(latencies) * 1_000_000 / row["elapsed_us"], 2),
            **percentiles, "errors": errors.total(), "timeouts": errors[-2], "expired": errors[-1],
            "error_pct": round(100 * errors.total() / total, 5),
            "timeout_pct": round(100 * errors[-2] / total, 5),
            "error_codes": json.dumps(dict(sorted(errors.items()))),
            "passes": p99 is not None and p99 <= 20 and errors.total() * 1000 <= total}


def read(root):
    meta = json.loads((root / "environment.json").read_text())
    stacks = meta.get("stacks", LEGACY_STACKS)
    if meta["contracts"] != {stack: "passed" for stack in stacks}:
        raise ValueError("All contracts must pass before interpretation (every measured stack)")
    entries = [json.loads(line) for line in (root / "runs.jsonl").read_text().splitlines()]
    pilot = meta.get("pilot", True)
    peak = meta.get("peak", False)
    grid = PEAK if peak else PILOT if pilot else RATES
    expected = {(kind, stack, iteration, phase, rate, seconds)
                for kind, rates in grid.items()
                for stack in stacks for iteration in (1, 2)
                for phase, rate, seconds in schedule(rates, pilot, peak)}
    keys = [(r["kind"], r["stack"], r["iteration"], r["phase"], r["rate"], r["seconds"])
            for r in entries]
    if set(keys) != expected or len(keys) != len(expected):
        raise ValueError("Incomplete or duplicated measurement matrix")
    names = [entry["file"] for entry in entries]
    if len(set(names)) != len(names) or set(names) != {p.name for p in root.glob("*.csv.gz")}:
        raise ValueError("Duplicate or unmatched raw samples")
    return [summarize(root, row) for row in entries]


def compare(rows):
    for kind in dict.fromkeys(r["kind"] for r in rows):
        for stack in dict.fromkeys(r["stack"] for r in rows):
            by_rate = collections.defaultdict(list)
            for row in rows:
                if row["stack"] == stack and row["kind"] == kind and row["phase"] == "sweep":
                    by_rate[row["rate"]].append(row)
            choices = []
            for rate, pair in sorted(by_rate.items()):
                if sorted(r["iteration"] for r in pair) != [1, 2]:
                    raise ValueError(f"Missing or duplicate repetition for {stack} {kind} {rate}")
                if all(r["passes"] for r in pair):
                    choices.append((rate, statistics.mean(r["ok_per_s"] for r in pair),
                                    max(r["p99_ms"] for r in pair)))
            yield (kind, stack, max(by_rate), *(choices[-1] if choices else (None, None, None)))


def render(rows):
    out = io.StringIO()
    writer = csv.DictWriter(out, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    return out.getvalue()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, default=Path("results"), nargs="?")
    parser.add_argument("--write", action="store_true", help="Write metrics.csv in the run directory")
    args = parser.parse_args()
    rows = read(args.root)
    csv_path = args.root / "metrics.csv"
    if args.write:
        csv_path.write_text(render(rows))
    elif csv_path.exists() and csv_path.read_text() != render(rows):
        raise ValueError("Stored metrics differ from raw samples")
    print("workload stack max_offered highest_passing_rate mean_ok_per_s worst_p99_ms")
    for result in compare(rows):
        print(*result)
