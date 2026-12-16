"""Recompute #756 quantiles and throughput from the recorded client samples."""
import argparse
import gzip
import json
from collections import defaultdict
from pathlib import Path
from statistics import median


def summarize(directory):
    report = json.loads((directory / "report.json").read_text())
    groups = defaultdict(list)
    print(directory, "cold-p99 steady-p50 steady-p99 req/s cpu-ms/req peak-MiB errors writes-in-tail")
    for run in report["runs"]:
        tag = run["tag"]
        for phase in ("cold", "steady"):
            row = run[phase]
            with gzip.open(directory / f"{tag}-{phase}.json.gz") as stream:
                operations = json.load(stream)
            times = sorted(us for samples in operations.values() for us in samples)
            n = len(times)
            if n != row["requests"] or round(n / row["elapsed_s"], 1) != row["throughput_rps"]:
                raise ValueError(f"{tag}-{phase}: inconsistent request count or throughput")
            for p in (50, 95, 99):
                if times[int(n * (p / 100))] / 1000 != row[f"p{p}_ms"]:
                    raise ValueError(f"{tag}-{phase}: inconsistent p{p}")
            if phase == "steady":
                cutoff = times[int(n * .99)]
                writes = sum(us >= cutoff for op in ("post", "put", "delete") for us in operations[op])
                total = sum(us >= cutoff for us in times)
                metrics = [run["cold"]["p99_ms"], row["p50_ms"], row["p99_ms"],
                           row["throughput_rps"], row["cpu_ms_req"], row["peak_rss_mib"]]
                groups[tag.rsplit("-", 1)[0]].append(metrics)
                print(tag, *(round(x, 5) for x in metrics), run["cold"]["errors"] + row["errors"],
                      f"{writes}/{total}")
    for group, values in groups.items():
        print(group, "median (range)", *(f"{median(col):.5g} ({min(col):.5g}-{max(col):.5g})"
                                       for col in zip(*values)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directories", type=Path, nargs="+")
    for directory in parser.parse_args().directories:
        summarize(directory)
