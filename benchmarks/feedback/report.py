#!/usr/bin/env python3
"""Markdown tables from benchmarks/feedback/results.json (#821): medians of all samples, min–max in brackets."""
import json
import statistics
import sys
from pathlib import Path

STAGES = [("build-cache fingerprint", ("build-fingerprint",)), ("parse+imports+visibility", ("visibility",)), ("program typecheck", ("typecheck",)),
          ("annotations", ("annotations",)), ("codegen (IR)", ("backend",)), ("LLVM verify", ("llvm-verify",)),
          ("LLVM opt", ("llvm-opt",)), ("LLVM llc", ("llvm-llc",)), ("runtime object", ("runtime",)),
          ("link", ("link",))]
SCENARIOS = ["uncached", "cold", "warm", "forced", "leaf-edit", "shared-edit"]


def med(values):
    values = [v for v in values if v is not None]
    if not values:
        return "–"
    m = statistics.median(values)
    return f"{m:,.0f}" if m >= 10 else f"{m:.1f}"


def span(values):
    return f"{med(values)} ({min(values):,.0f}–{max(values):,.0f})" if values else "–"


def wall_table(projects):
    lines = ["| Project | Command | " + " | ".join(SCENARIOS) + " |", "|---|---|" + "---|" * len(SCENARIOS)]
    for name, p in projects.items():
        for command in ("check", "build"):
            cells = [span([r["wall_ms"] for r in p["runs"].get(f"{command}/{s}", [])]) for s in SCENARIOS]
            lines.append(f"| {name} | {command} | " + " | ".join(cells) + " |")
    return "\n".join(lines)


def stage_table(projects, command):
    scen = [s for s in SCENARIOS if command == "build" or s != "forced"]
    lines = []
    for name, p in projects.items():
        lines.append(f"\n**{name}, `{command}`** (median ms of the stage's summed calls)\n")
        lines.append("| Stage | " + " | ".join(scen) + " |")
        lines.append("|---|" + "---|" * len(scen))
        for label, keys in STAGES:
            row = []
            seen = False
            for s in scen:
                vals = []
                for r in p["runs"].get(f"{command}/{s}", []):
                    present = [r["stages"][k]["ms"] for k in keys if k in r["stages"]]
                    vals.append(sum(present) if present else 0.0)
                    seen |= bool(present)
                row.append(med(vals))
            if seen:
                lines.append(f"| {label} | " + " | ".join(row) + " |")
    return "\n".join(lines)


def cache_table(projects):
    lines = ["| Project | Command | Scenario | Frontend hits / misses | Build cache | Runtime cache |",
             "|---|---|---|---|---|---|"]
    for name, p in projects.items():
        for key, runs in p["runs"].items():
            c = runs[0]["cache"]
            fh = sum(v for k, v in c.items() if k.startswith("frontend:") and k.endswith("hit"))
            fm = sum(v for k, v in c.items() if k.startswith("frontend:") and k.endswith("miss"))
            fd = sum(v for k, v in c.items() if k.startswith("frontend:") and k.endswith("disabled"))
            front = f"{fh} / {fm}" + (f" ({fd} disabled)" if fd else "")
            build = ", ".join(f"{k.split(':', 1)[1]} {v}" for k, v in sorted(c.items()) if k.startswith("build:")) or "–"
            runtime = ", ".join(f"{k.split(':', 1)[1]} {v}" for k, v in sorted(c.items()) if k.startswith("runtime:")) or "–"
            command, scenario = key.split("/")
            lines.append(f"| {name} | {command} | {scenario} | {front} | {build} | {runtime} |")
    return "\n".join(lines)


def agreement(projects):
    total = mismatches = 0
    detail = []
    for name, p in projects.items():
        for key, runs in p["runs"].items():
            for i, r in enumerate(runs):
                m = r.get("matches_uncached")
                if m is None:
                    continue
                total += 1
                bad = [k for k, ok in m.items() if not ok]
                if bad:
                    mismatches += 1
                    detail.append(f"{name} {key} sample {i}: {', '.join(bad)}")
    return total, mismatches, detail


def duplicates(projects):
    lines = []
    for name, p in projects.items():
        runs = p["runs"].get("check/warm", []) + p["runs"].get("check/cold", [])
        if runs:
            r = runs[0]
            lines.append(f"| {name} | {r['diagnostics']} | {r['distinct_diagnostics']} |")
    return "| Project | Diagnostic lines (check) | Distinct |\n|---|---|---|\n" + "\n".join(lines)


if __name__ == "__main__":
    data = json.loads(Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).parent / "results.json").read_text())
    projects = data["projects"]
    print("### Wall time (ms, median of samples, min–max)\n")
    print(wall_table(projects))
    print("\n### Stages\n")
    print(stage_table(projects, "check"))
    print(stage_table(projects, "build"))
    print("\n### Cache activity (first sample of each cell)\n")
    print(cache_table(projects))
    total, bad, detail = agreement(projects)
    print(f"\n### Agreement with cache-disabled runs\n\n{total - bad} of {total} cached samples matched the "
          "cache-disabled run of the same inputs in exit status, diagnostics, executable sha256 and program output.")
    for d in detail:
        print(f"- mismatch: {d}")
    print("\n### Duplicate diagnostics\n")
    print(duplicates(projects))
    for name, p in projects.items():
        if p.get("closures"):
            c = p["closures"]
            print(f"\n**{name} import closures:** {c['entries']} entry programs (src/Main plus each test) over "
                  f"{c['unique_files']} project files; their closures add up to {c['sum_closure_files']:,} files, "
                  f"i.e. {c['repeated_file_visits']:,} file visits beyond one per file.")
