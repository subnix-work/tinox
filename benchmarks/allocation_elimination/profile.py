"""Run the historical #711 A/B or validate the current serializer paths (#709)."""
import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import socket
import statistics
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.request import urlopen

HERE = Path(__file__).resolve().parent
SERVICE = HERE.parent / "service_latency"
SWITCH = "TINOX_EXPERIMENT_LOCAL_JSON_BUILDER"


def item(i):
    return dict(id=i, name=f"item-{i}", tags=f"alpha,beta,gamma-{i % 17}",
                score=round(0.5 + i / 1000, 3))


def build(compiler, project, mode, variant, port):
    root = compiler.parents[2]
    env = dict(os.environ, TINOX_PORT=str(port), TINOX_PATH=str(root / "crates/tinox-core"),
               TINOX_RUNTIME_PATH=str(root / "runtime/runtime.c"))
    env.pop("TINOX_CFLAGS", None)
    env.pop(SWITCH, None)
    env.pop("TINOX_GC", None)
    if variant in ("control", "prototype"):
        env[SWITCH] = "1" if variant == "prototype" else "0"
    else:
        env["TINOX_GC"] = variant
    exe = project / variant
    started = time.perf_counter()
    subprocess.run([compiler, "build", "--force", *mode, "Main.tnx", "-o", exe],
                   cwd=project, env=env, check=True, stdout=subprocess.DEVNULL)
    seconds = time.perf_counter() - started
    ir = exe.with_suffix(".ll").read_text()
    for cls in ("Item", "Report"):
        body = re.search(rf'define i8\* @{cls}_toJson\([^\n]+\n(.*?)^}}', ir, re.S | re.M)
        assert body, (variant, cls)
        expected = "jsonBuilderCreate"
        if variant == "tinox":
            expected = "tinox_json_render"
        elif variant == "prototype" and cls == "Item":
            expected = "tinox_json_with_local_builder"
        calls = re.findall(r"call i8\* @(jsonBuilderCreate|tinox_json_render|tinox_json_with_local_builder)\(", body[1])
        assert calls == [expected], (variant, cls, calls)
    return exe, seconds


def focused(exe):
    start = time.perf_counter()
    output = subprocess.check_output([exe], text=True, timeout=30).splitlines()
    elapsed = time.perf_counter() - start
    total, allocated, used, saved, alias, report = output
    assert alias == "via-list" and int(allocated) > 0
    assert int(total) == 100000 * len(json.dumps(item(42), separators=(",", ":")))
    assert json.loads(saved) == dict(item(42), name="a" * 1024 + '"')
    assert json.loads(report) == dict(count=1, items=[dict(item(42), name="via-list")])
    return dict(process_s=elapsed, allocated_bytes=int(allocated), post_gc_used_estimate=int(used))


def service(exe, port):
    def get(path):
        with urlopen(f"http://127.0.0.1:{port}/{path}", timeout=5) as response:
            return response.read()

    expected = dict(count=200, items=[item(i) for i in range(200)])
    with subprocess.Popen([exe], stdout=subprocess.DEVNULL,
                          env=dict(os.environ, TINOX_HTTP_WORKERS="2")) as proc:
        try:
            deadline = time.monotonic() + 15
            while True:
                if proc.poll() is not None:
                    raise RuntimeError(f"service exited with {proc.returncode}")
                try:
                    get("stats")
                    break
                except OSError:
                    if time.monotonic() >= deadline:
                        raise
                    time.sleep(0.05)
            for _ in range(10):
                assert json.loads(get("report/200")) == expected
            before = json.loads(get("stats"))
            latencies = []
            for _ in range(100):
                start = time.perf_counter_ns()
                payload = get("report/200")
                latencies.append((time.perf_counter_ns() - start) / 1e6)
                assert json.loads(payload) == expected
            after = json.loads(get("stats"))
            assert after["allocatedBytes"] > before["allocatedBytes"]
            rss = re.search(r"VmRSS:\s+(\d+) kB", Path(f"/proc/{proc.pid}/status").read_text())
            return dict(allocated_bytes=after["allocatedBytes"] - before["allocatedBytes"],
                        reserved_heap_bytes=after["id"], rss_kib=int(rss[1]),
                        median_ms=statistics.median(latencies), latency_ms=latencies)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path, help="repository with target/ci/tinox built")
    parser.add_argument("output", type=Path)
    parser.add_argument("--historical", action="store_true", help="use the pinned #711 compiler")
    args = parser.parse_args()
    root = args.checkout.resolve()
    compiler = root / "target/ci/tinox"
    if not __debug__:
        raise SystemExit("Run without -O so correctness checks are enabled")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    if args.historical and revision != "5814fe3e4f175d42c3a3ca162ea2b1a377ba36ab":
        raise SystemExit("Expected the #711 prototype checkout")
    variants = ("control", "prototype") if args.historical else ("boehm", "tinox")
    cpu = re.search(r"^model name\s*:\s*(.+)$", Path("/proc/cpuinfo").read_text(), re.M)
    results = dict(kernel=platform.release(), machine=platform.machine(),
                   cpu=cpu[1] if cpu else platform.machine(), available_cpus=len(os.sched_getaffinity(0)),
                   compiler=subprocess.check_output([compiler, "--version"], text=True).strip(),
                   revision=revision, compiler_sha256=hashlib.sha256(compiler.read_bytes()).hexdigest(),
                   runtime_sha256=hashlib.sha256((root / "runtime/runtime.c").read_bytes()).hexdigest(),
                   runs=[])
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        shutil.copy(root / "benchmarks/service_latency/tinox.toml", project)
        for name in ("Item", "Report", "BenchController", "Stats"):
            source = SERVICE / f"{name}.tnx"
            if name in ("Item", "Report"):
                assert source.read_bytes() == (HERE / source.name).read_bytes(), f"Fixture drift in {name}"
            shutil.copy(source, project)
        subprocess.run([compiler, "install"], cwd=project, check=True, timeout=90)
        results["lock"] = (project / "tinox.lock").read_text()
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        for workload in ("focused", "service"):
            shutil.copy((HERE if workload == "focused" else SERVICE) / "Main.tnx", project)
            modes = {"release": ["--release"]}
            if workload == "focused":
                modes.update(debug=["--debug"], checked=["--debug", "--checked"])
            for name, flags in modes.items():
                print(workload, name, flush=True)
                for variant in variants:
                    build(compiler, project, flags, variant, port)
                for trial in range(4):
                    for variant in (variants[::-1] if trial % 2 else variants):
                        exe, seconds = build(compiler, project, flags, variant, port)
                        sample = focused(exe) if workload == "focused" else service(exe, port)
                        results["runs"].append(dict(workload=workload, mode=name, variant=variant,
                                                    trial=trial, build_s=seconds, **sample))
    args.output.write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
