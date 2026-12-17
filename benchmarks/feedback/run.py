#!/usr/bin/env python3
"""Cold, warm and incremental compiler feedback (#821).

Three projects, each measured in its own isolated copy with private cache directories:

  small-cli   a two-file @Command program (entry GreetCommand.tnx, helper Greeting.tnx)
  service     examples/reference_crud_inventory (REST + OIDC + ORM + migrations, installed packages)
  large       a generated 122-file project: Main, a leaf, a shared module every module imports, 120 densely
              connected modules (each imports the next 8) and 40 test files importing them (tests/)

Scenarios per project and command (check, build), `--samples` times each:

  uncached     frontend, build and runtime caches disabled (the reference for outputs)
  cold         caches enabled but empty (includes compiling the C runtime once)
  warm         nothing changed since the previous run
  forced       `build --force` (build only)
  leaf-edit    a body edit in a file nothing but the entry imports
  shared-edit  a body edit in a file every module depends on

Every edit writes content no earlier sample wrote. After each cached run the same inputs are checked or built
again in the same directory with all caches disabled: diagnostics (normalized), executable bytes (sha256) and,
for the runnable projects, the program's output must match. Mismatches are recorded per sample.

Per run it records the wall time, per-stage timings from TINOX_TIMINGS=1 and cache hit/miss counts from
TINOX_CACHE_TRACE=1. For `check` it also counts duplicate diagnostics and repeated dependency checks: whole-program
checks (one per entry program) re-walk their import closure, so sum(closure sizes) - unique files is the number of
file visits beyond one per file.

  python3 run.py --out results.json [--samples 5]
"""
import argparse
import collections
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
TINOX = REPO / "target/release/tinox"
TIMING = re.compile(r"\[(?:frontend-)?timing\] (\S+) ([0-9.]+) ms")
CACHE = re.compile(r"\[(frontend|build|runtime)-cache\] (\S+)(?: (\S+))?")
MANIFEST = '[package]\ncompiler = "2.9.11"\nname = "{name}"\nversion = "1.0.0"\n\n[analysis]\nlevel = "warn"\n'
MODULES, DEGREE, TESTS = 120, 8, 40


def write_small(root):
    (root / "tinox.toml").write_text(MANIFEST.format(name="small_cli"))
    (root / "Greeting.tnx").write_text(
        "class Greeting\n{\n    fnc text(name: String, loud: Bool) -> String\n    {\n"
        "        const base = \"Hello, \" + name + \"!\"\n        if (loud)\n        {\n"
        "            return base.toUpperCase()\n        }\n        return base\n    }\n}\n")
    (root / "GreetCommand.tnx").write_text(
        "import Greeting\n\n@Command(\"greet\", \"A friendly greeting tool\", \"1.0.0\")\nclass GreetCommand\n{\n"
        "    @Option(\"--name,-n\", \"Name to greet\")\n    var name: String\n\n"
        "    @Option(\"--loud,-l\", \"Use uppercase output\")\n    var loud: Bool\n\n"
        "    fn run() -> Int64\n    {\n        println(Greeting::text(this.name, this.loud))\n        return 0\n    }\n}\n")
    return {"entry": "GreetCommand.tnx", "leaf": ("GreetCommand.tnx", "fn run() -> Int64"),
            "shared": ("Greeting.tnx", "fnc text("), "run": ["--name", "bench"], "check_all": False}


def write_service(root):
    for f in (REPO / "examples/reference_crud_inventory").iterdir():
        if f.name not in (".tinox",):
            (shutil.copytree if f.is_dir() else shutil.copyfile)(f, root / f.name)
    subprocess.run([str(TINOX), "install"], cwd=root, check=True, capture_output=True)
    return {"entry": "Main.tnx", "leaf": ("Main.tnx", "fnc main() -> Int32"),
            "shared": ("Inventory.tnx", "fn list() -> List<Item>"), "run": None, "check_all": False}


def write_large(root):
    src, tests = root / "src", root / "tests"
    src.mkdir()
    tests.mkdir()
    (root / "tinox.toml").write_text(MANIFEST.format(name="large"))
    # One deliberate finding in the shared module, to count how often it is reported.
    (src / "Shared.tnx").write_text(
        "class Shared\n{\n    fnc base(x: Int64) -> Int64\n    {\n        return x % 97\n    }\n\n"
        "    fnc wide(a: Int64, b: Int64, c: Int64, d: Int64, e: Int64, f: Int64, g: Int64, h: Int64) -> Int64\n"
        "    {\n        return a + b + c + d + e + f + g + h\n    }\n}\n")
    for i in range(MODULES):
        deps = [f"M{j}" for j in range(i + 1, min(MODULES, i + 1 + DEGREE))]
        calls = "".join(f" + {d}::k()" for d in deps[1:])
        nxt = f" + {deps[0]}::get(x)" if deps else ""
        (src / f"M{i}.tnx").write_text(
            "import Shared\n" + "".join(f"import {d}\n" for d in deps)
            + f"\nclass M{i}\n{{\n    fnc k() -> Int64\n    {{\n        return {i}\n    }}\n\n"
            f"    fnc get(x: Int64) -> Int64\n    {{\n        return Shared::base(x + {i}){nxt}{calls}\n    }}\n}}\n")
    (src / "Leaf.tnx").write_text("class Leaf\n{\n    fnc label() -> String\n    {\n        return \"large\"\n    }\n}\n")
    (src / "Main.tnx").write_text(
        "import Leaf\nimport M0\n\nclass Main\n{\n    fnc main() -> Int32\n    {\n"
        "        println(Leaf::label() + \" \" + M0::get(1).toString())\n        return 0\n    }\n}\n")
    for t in range(TESTS):
        m = (t * 3) % MODULES
        (tests / f"T{t}Test.tnx").write_text(
            f"import M{m}\n\nclass T{t}Test\n{{\n    @Test\n    fn get() -> Bool\n    {{\n"
            f"        return M{m}::get(0) > 0\n    }}\n}}\n")
    return {"entry": "src/Main.tnx", "leaf": ("src/Leaf.tnx", "fnc label() -> String"),
            "shared": ("src/Shared.tnx", "fnc base(x: Int64) -> Int64"), "run": [], "check_all": True}


PROJECTS = {"small-cli": write_small, "service": write_service, "large": write_large}


def edit(root, target, marker):
    """Insert a harmless statement at the top of the anchored method body."""
    path, anchor = target
    lines = (root / path).read_text().splitlines(keepends=True)
    for i, line in enumerate(lines):
        if anchor in line:
            j = i if line.rstrip().endswith("{") else i + 1
            indent = re.match(r"\s*", lines[j])[0] + "    "
            lines.insert(j + 1, f"{indent}const benchEdit{marker} = {marker}\n")
            (root / path).write_text("".join(lines))
            return
    raise RuntimeError(f"anchor {anchor!r} not found in {path}")


def env_for(caches, cache_root, enabled):
    env = dict(os.environ, TINOX_TIMINGS="1", TINOX_CACHE_TRACE="1",
               TINOX_FRONTEND_CACHE_DIR=str(cache_root / "frontend"),
               TINOX_RUNTIME_CACHE_DIR=str(cache_root / "runtime"))
    for name in ("TINOX_FRONTEND_CACHE", "TINOX_BUILD_CACHE", "TINOX_RUNTIME_CACHE"):
        env[name] = "1" if enabled else "0"
    return env


def normalize(stderr, root):
    """Diagnostics only: drop timing/trace lines and the C compiler's own runtime warnings, and replace the
    project's absolute path so the cached and the reference copy compare equal."""
    stderr = stderr.replace(str(root.resolve()), "<project>").replace(str(root), "<project>")
    keep = []
    for line in stderr.splitlines():
        if TIMING.search(line) or CACHE.match(line) or "runtime.c" in line or "openssl" in line.lower():
            continue
        if line.startswith(("warning:", "error:")) or re.match(r"\S+\.tnx:\d+:\d+: ", line):
            keep.append(line)
    return keep


def invoke(root, meta, command, env, force=False):
    args = [str(TINOX), command]
    if command == "build":
        args += [meta["entry"], "-o", "app"] + (["--force"] if force else [])
    elif not meta["check_all"]:
        args.append(meta["entry"])
    start = time.perf_counter()
    proc = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
    wall_ms = (time.perf_counter() - start) * 1000
    stages, cache = {}, collections.Counter()
    for line in proc.stderr.splitlines():
        m = TIMING.search(line)
        if m:
            s = stages.setdefault(m[1], {"calls": 0, "ms": 0.0})
            s["calls"] += 1
            s["ms"] = round(s["ms"] + float(m[2]), 3)
        c = CACHE.match(line)
        if c:
            kind = c[3] if c[1] == "frontend" else c[2].rstrip(":")
            cache[f"{c[1]}:{c[2] if c[1] == 'frontend' else ''}{kind}".replace("::", ":")] += 1
    diags = normalize(proc.stderr, root)
    result = {"exit": proc.returncode, "wall_ms": round(wall_ms, 1), "stages": stages, "cache": dict(cache),
              "diagnostics": len(diags), "distinct_diagnostics": len(set(diags))}
    if command == "build" and proc.returncode == 0:
        result["sha256"] = hashlib.sha256((root / "app").read_bytes()).hexdigest()
        if meta["run"] is not None:
            out = subprocess.run([str(root / "app"), *meta["run"]], capture_output=True, text=True, timeout=30)
            result["program_output"] = out.stdout
    return result, diags


def closure_stats(root, meta):
    """Import closures of every entry program in a project-wide check (src/Main + each test)."""
    files = {p.stem: p for p in root.rglob("*.tnx") if ".tinox" not in p.parts}
    imports = {name: re.findall(r"(?m)^import (\w+)$", p.read_text()) for name, p in files.items()}

    def closure(name):
        seen, todo = set(), [name]
        while todo:
            n = todo.pop()
            if n in seen or n not in files:
                continue
            seen.add(n)
            todo.extend(imports[n])
        return seen

    entries = ["Main"] + sorted(n for n, p in files.items() if p.parent.name == "tests")
    sizes = [len(closure(e)) for e in entries]
    return {"entries": len(entries), "unique_files": len(files), "sum_closure_files": sum(sizes),
            "repeated_file_visits": sum(sizes) - len(files)}


def sample(project, write, scenario, command, index, work, runtime_cache):
    root = work / f"{project}-{command}-{scenario}-{index}"
    root.mkdir()
    meta = write(root)
    cache_root = work / f"cache-{project}-{command}-{scenario}-{index}"
    cache_root.mkdir()
    if scenario != "cold":
        # Every scenario but cold starts from a populated runtime cache, so it measures the project, not runtime.c.
        shutil.copytree(runtime_cache, cache_root / "runtime")
    enabled = env_for(meta, cache_root, True)
    disabled = env_for(meta, cache_root, False)
    if scenario in ("warm", "forced", "leaf-edit", "shared-edit"):
        invoke(root, meta, command, enabled)            # populate
    if scenario == "leaf-edit":
        edit(root, meta["leaf"], 1000 + index)
    if scenario == "shared-edit":
        edit(root, meta["shared"], 2000 + index)
    if scenario == "uncached":
        result, _ = invoke(root, meta, command, disabled)
        return result
    result, diags = invoke(root, meta, command, enabled, force=scenario == "forced")
    # The same inputs, in the same directory (the executable embeds the project path), without any cache:
    # findings, executable bytes and program output must agree.
    reference, ref_diags = invoke(root, meta, command, env_for(meta, cache_root / "none", False))
    result["matches_uncached"] = {
        "exit": result["exit"] == reference["exit"],
        "diagnostics": sorted(set(diags)) == sorted(set(ref_diags)),
        "sha256": result.get("sha256") == reference.get("sha256"),
        "program_output": result.get("program_output") == reference.get("program_output"),
    }
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--samples", type=int, default=5)
    ap.add_argument("--projects", nargs="+", choices=list(PROJECTS), default=list(PROJECTS))
    args = ap.parse_args()
    data = {"meta": {"date_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                     "git_commit": subprocess.run(["git", "-C", str(REPO), "rev-parse", "HEAD"],
                                                  capture_output=True, text=True).stdout.strip(),
                     "tinox": subprocess.run([str(TINOX), "--version"], capture_output=True, text=True).stdout.strip(),
                     "tinox_sha256": hashlib.sha256(TINOX.read_bytes()).hexdigest(),
                     "cpu": re.search(r"model name\s+: (.*)", Path("/proc/cpuinfo").read_text())[1],
                     "kernel": platform.release(), "samples": args.samples},
            "projects": {}}
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        # One populated runtime cache shared (copied) by every non-cold sample.
        warmup = work / "runtime-warmup"
        warmup.mkdir()
        meta = write_small(warmup)
        invoke(warmup, meta, "build", env_for(meta, work / "runtime-seed", True))
        runtime_cache = work / "runtime-seed" / "runtime"
        for project in args.projects:
            write = PROJECTS[project]
            probe = work / f"{project}-probe"
            probe.mkdir()
            pmeta = write(probe)
            entry = {"closures": closure_stats(probe, pmeta) if pmeta["check_all"] else None, "runs": {}}
            for command in ("check", "build"):
                for scenario in ("uncached", "cold", "warm", "forced", "leaf-edit", "shared-edit"):
                    if scenario == "forced" and command == "check":
                        continue
                    runs = []
                    for i in range(args.samples):
                        print(project, command, scenario, i, flush=True)
                        runs.append(sample(project, write, scenario, command, i, work, runtime_cache))
                    entry["runs"][f"{command}/{scenario}"] = runs
            data["projects"][project] = entry
    args.out.write_text(json.dumps(data, indent=1) + "\n")
    print("wrote", args.out)


if __name__ == "__main__":
    main()
