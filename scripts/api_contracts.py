#!/usr/bin/env python3
"""Check docs/api-contracts.toml against the signatures the compiler exports (#805).

    python3 scripts/api_contracts.py check [--tinox target/release/tinox]

For every listed class, `tinox describe <symbol> --file <source> --json` gives the exported members.
The check fails when:
- a public member has no inventory entry, or an entry names a member that is no longer exported;
- an entry's signature differs from the exported one;
- a contract family is unknown, a required field is missing, or "unknown" lacks a follow_up issue;
- a contract family used in the inventory has no migration example in docs/api-contracts.md.
"""
import argparse
import json
import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INVENTORY = ROOT / "docs" / "api-contracts.toml"
GUIDE = ROOT / "docs" / "api-contracts.md"
FAMILIES = {"absence", "recoverable", "typed-exception", "string-exception", "termination", "sentinel",
            "infallible", "unknown"}
FIELDS = ("mutation", "ownership", "thread_safety", "blocking", "cancellation")
# Families whose callers have something to migrate; each needs a "### Migration: <family>" section.
MIGRATED = {"absence", "recoverable", "typed-exception", "string-exception", "termination", "sentinel"}


def describe(tinox, symbol, source):
    out = subprocess.run([str(tinox), "describe", symbol, "--file", str(ROOT / source), "--json"],
                         cwd=ROOT, capture_output=True, text=True, timeout=120)
    try:
        data = json.loads(out.stdout)
    except json.JSONDecodeError:
        raise ValueError(f"{symbol}: tinox describe printed no JSON: {out.stderr.strip() or out.stdout.strip()}")
    if not data.get("success"):
        raise ValueError(f"{symbol}: {data.get('error', {}).get('message', 'describe failed')}")
    return {m["name"]: m["signature"] for m in data["symbol"]["members"] if m.get("visibility") != "private"}


def check_inventory(inventory, exported_by_symbol, guide_text):
    """Returns a list of problems; exported_by_symbol maps symbol -> {member: signature}."""
    problems = []
    used = set()
    for cls in inventory.get("class", []):
        symbol = cls.get("symbol", "?")
        defaults = cls.get("defaults", {})
        exported = exported_by_symbol.get(symbol)
        if exported is None:
            problems.append(f"{symbol}: no exported signatures")
            continue
        listed = {}
        for m in cls.get("members", []):
            name = m.get("name", "?")
            where = f"{symbol}.{name}"
            if name in listed:
                problems.append(f"{where}: listed twice")
            listed[name] = m
            contract = m.get("contract") or []
            if not contract:
                problems.append(f"{where}: no contract family")
            for family in contract:
                if family not in FAMILIES:
                    problems.append(f"{where}: unknown contract family {family!r}")
                used.add(family)
            unknown = "unknown" in contract
            for field in FIELDS:
                value = m.get(field, defaults.get(field))
                if not value:
                    problems.append(f"{where}: missing {field}")
                elif value == "unknown":
                    unknown = True
            if unknown and not m.get("follow_up"):
                problems.append(f"{where}: unknown behavior needs a follow_up issue")
            if name in exported and m.get("signature") != exported[name]:
                problems.append(f"{where}: signature changed: inventory {m.get('signature')!r}, exported {exported[name]!r}")
        for name in sorted(exported.keys() - listed.keys()):
            problems.append(f"{symbol}.{name}: exported but not classified ({exported[name]})")
        for name in sorted(listed.keys() - exported.keys()):
            problems.append(f"{symbol}.{name}: classified but no longer exported")
    for family in sorted(used & MIGRATED):
        if f"### Migration: {family}" not in guide_text:
            problems.append(f"docs/api-contracts.md: no '### Migration: {family}' example")
    return problems


def migration_examples(guide_text):
    """(family, code, expected stdout lines) for each fenced tinox block under '### Migration: <family>'."""
    examples = []
    for m in re.finditer(r"^### Migration: (\S+)\n(.*?)(?=^##|\Z)", guide_text, re.S | re.M):
        for block in re.findall(r"```tinox\n(.*?)```", m.group(2), re.S):
            expect = [line[len("// expect: "):] for line in block.splitlines() if line.startswith("// expect: ")]
            examples.append((m.group(1), block, expect))
    return examples


def run_examples(tinox, guide_text):
    problems = []
    for family, code, expect in migration_examples(guide_text):
        if not expect:
            problems.append(f"migration example for {family} has no // expect: lines")
            continue
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "Main.tnx").write_text(code)
            out = subprocess.run([str(tinox), "run", "Main.tnx"], cwd=tmp, capture_output=True, text=True, timeout=300)
        lines = [line for line in out.stdout.splitlines() if line.strip()]
        if out.returncode != 0 or lines != expect:
            problems.append(f"migration example for {family}: exit {out.returncode}, expected {expect}, got {lines} {out.stderr.strip()[:300]}")
    return problems


def summary(inventory):
    counts, follow_ups = {}, set()
    total = 0
    for cls in inventory.get("class", []):
        for m in cls.get("members", []):
            total += 1
            for family in m.get("contract", []):
                counts[family] = counts.get(family, 0) + 1
            if m.get("follow_up"):
                follow_ups.add(m["follow_up"])
    families = ", ".join(f"{k} {v}" for k, v in sorted(counts.items()))
    return f"{total} members classified ({families}); follow-ups: {', '.join(sorted(follow_ups)) or 'none'}"


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["check"])
    ap.add_argument("--tinox", default=str(ROOT / "target" / "release" / "tinox"))
    args = ap.parse_args(argv)
    # Examples run in a temporary directory, so a relative compiler path must be resolved first.
    args.tinox = str(Path(args.tinox).resolve())
    inventory = tomllib.loads(INVENTORY.read_text())
    exported, problems = {}, []
    for cls in inventory.get("class", []):
        try:
            exported[cls["symbol"]] = describe(args.tinox, cls["symbol"], cls["source"])
        except (ValueError, OSError, subprocess.SubprocessError) as e:
            problems.append(str(e))
    guide = GUIDE.read_text()
    problems += check_inventory(inventory, exported, guide)
    problems += run_examples(args.tinox, guide)
    for p in problems:
        print("api contracts:", p, file=sys.stderr)
    if problems:
        print(f"api contracts: {len(problems)} problem(s) in docs/api-contracts.toml", file=sys.stderr)
        return 1
    print("api contracts:", summary(inventory))
    return 0


if __name__ == "__main__":
    sys.exit(main())
