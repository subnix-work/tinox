#!/usr/bin/env python3
"""Build the services, check their contracts, then sample each in isolation."""
import argparse
import contextlib
import gzip
import hashlib
import http.client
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
COMPILER = REPO / "target/release/tinox"
PG = "postgres@sha256:6567bca8d7bc8c82c5922425a0baee57be8402df92bae5eacad5f01ae9544daa"
APP = ["--cpuset-cpus=2,3", "--cpus=2", "--memory=256m", "--memory-swap=256m"]
DB = ["--cpuset-cpus=4,5", "--cpus=2", "--memory=512m", "--memory-swap=512m"]
STACKS = ["tinox", "go", "rust"]
# Committed result directories from before the Rust fixture (#823) only measured these two.
LEGACY_STACKS = ["tinox", "go"]
RUST = "rustc 1.100.1"
SCHEMA = "CREATE TABLE items (id bigint PRIMARY KEY, value bigint NOT NULL)"
SEED = "TRUNCATE items; INSERT INTO items SELECT i,1 FROM generate_series(1,1024) i"


def run(*cmd, cwd=HERE, env=None):
    return subprocess.check_output(cmd, cwd=cwd, env=env, text=True).strip()


def docker(*args):
    return run("docker", *args)


def compile_services(work):
    if not re.match(r"go version go1\.27\.5[ -]", run("go", "version")):
        raise RuntimeError("The reference build uses Go 1.27.5")
    if not run("rustc", "--version").startswith(RUST + " "):
        raise RuntimeError("The reference build uses " + RUST)
    for stack in STACKS:
        (work / stack).mkdir()
    project = work / "project"
    shutil.copytree(HERE / "tinox", project, ignore=shutil.ignore_patterns("tinox.lock", ".tinox"))
    run(COMPILER, "install", cwd=project)
    if (project / "tinox.lock").read_bytes() != (HERE / "dependencies.lock").read_bytes():
        raise RuntimeError("Tinox dependencies differ from the reference lock")
    run(COMPILER, "build", "--release", "-o", project / "app",
        env=dict(os.environ, TINOX_PORT="8080"), cwd=project)
    shutil.move(project / "app", work / "tinox/app")
    for name, source in [("go/app", "."), ("load", "./load")]:
        run("go", "build", "-mod=readonly", "-buildvcs=false", "-trimpath", "-ldflags=-s -w", "-o",
            work / name, source, cwd=HERE / "go", env=dict(os.environ, CGO_ENABLED="0"))
    run("cargo", "build", "--release", "--locked", "--target-dir", work / "rust-target", cwd=HERE / "rust")
    shutil.copyfile(work / "rust-target/release/app", work / "rust/app")
    (work / "rust/app").chmod(0o755)


def package(work, stack, tag):
    root = work / stack
    entry = ["/bin/app"]
    if stack != "go":  # Tinox and Rust link glibc dynamically; ship the resolved libraries.
        linked = run("ldd", root / "app")
        if "not found" in linked:
            raise RuntimeError(linked)
        for lib in re.findall(r"(/[^ ]+) \(0x", linked):
            shutil.copyfile(lib, root / Path(lib).name)
        loader = root / "ld-linux-x86-64.so.2"
        loader.chmod(0o755)
        entry = ["/bin/" + loader.name, "--library-path", "/bin"] + entry
    (root / "Dockerfile").write_text(
        "FROM scratch\nCOPY . /bin/\nUSER 10001\nENTRYPOINT " + json.dumps(entry) + "\n")
    docker("build", "-q", "--network=none", "-t", tag, str(root))
    return {"executable_bytes": (root / "app").stat().st_size,
            "image_bytes": int(docker("image", "inspect", "-f", "{{.Size}}", tag)),
            "files": {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(root.iterdir())}}


def sql(db, query):
    return docker("exec", db, "psql", "-XAtq", "-v", "ON_ERROR_STOP=1",
                  "-U", "bench", "-d", "bench", "-c", query)


def request(conn, method, path, status, expected, data=None):
    body = json.dumps(data) if data is not None else None
    conn.request(method, path, body=body, headers={"Content-Type": "application/json"})
    reply = conn.getresponse()
    raw = reply.read()
    if (reply.status != status or reply.getheader("Content-Type", "").split(";")[0] != "application/json"
            or json.loads(raw) != expected or reply.will_close):
        raise RuntimeError((method, path, status, expected, reply.status, reply.getheaders(), raw[:200]))


def verify(db, port):
    sql(db, "TRUNCATE items")
    with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=3)) as conn:
        for value in (0, 1, 1000, 1001, -1):
            valid = 1 <= value <= 1000
            data = {"value": value}
            request(conn, "POST", "/validate", 200 if valid else 422, data if valid else {}, data)
        for method, status, value, state in [
            ("GET", 404, None, ""), ("PUT", 404, None, ""), ("DELETE", 404, None, ""),
            ("POST", 201, 1, "7|1"), ("POST", 409, None, "7|1"), ("GET", 200, 1, "7|1"),
            ("PUT", 200, 2, "7|2"), ("GET", 200, 2, "7|2"), ("DELETE", 200, 2, ""),
            ("GET", 404, None, "")
        ]:
            request(conn, method, "/items/7", status, {"value": value} if value else {})
            actual = sql(db, "SELECT id, value FROM items ORDER BY id")
            if actual != state:
                raise RuntimeError((method, state, actual))


@contextlib.contextmanager
def container(*options):
    name = "tinox-707-" + uuid.uuid4().hex[:12]
    try:
        docker("run", "-d", "--name", name, *options)
        yield name
    except Exception:
        subprocess.run(["docker", "logs", "--tail", "20", name], check=False)
        raise
    finally:
        subprocess.run(["docker", "rm", "-fv", name], check=True, stdout=subprocess.DEVNULL)


@contextlib.contextmanager
def service(net, image):
    start = time.monotonic()
    with container("--network", net, *APP, "-p", "127.0.0.1::8080", image) as name:
        port = int(docker("port", name, "8080/tcp").rsplit(":", 1)[1])
        while True:
            try:
                with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=1)) as conn:
                    request(conn, "POST", "/validate", 200, {"value": 7}, {"value": 7})
                break
            except (OSError, http.client.HTTPException):
                if time.monotonic() - start > 10:
                    raise
                time.sleep(0.02)
        yield name, port, round((time.monotonic() - start) * 1000, 3)


# The first phase immediately follows readiness. The sweep and sustained
# phase reuse the process, with a fresh dataset before every DB phase.
PEAK = {"json": (2000, 400000)}
PILOT = {"json": (2000, 16000, 64000), "crud": (400, 2400, 12000), "mixed": (500, 3000, 20000)}
RATES = {"json": (2000, 16000, 64000, 200000), "crud": (400, 1200, 2400, 8000),
         "mixed": (500, 1500, 3000, 12000)}


def sample(work, dest, name, port, kind, rate, seconds):
    pid = docker("inspect", "-f", "{{.State.Pid}}", name)
    proc = Path("/proc") / pid
    group = next(line[3:] for line in (proc / "cgroup").read_text().splitlines() if line.startswith("0::"))
    cgroup = Path("/sys/fs/cgroup") / group.lstrip("/")

    def usage():
        return int(dict(line.split() for line in (cgroup / "cpu.stat").read_text().splitlines())["usage_usec"])

    rss = memory = 0
    before = usage()
    with tempfile.TemporaryFile() as raw:
        cmd = ["taskset", "-c", "6-9", work / "load", "-base", f"http://127.0.0.1:{port}",
               "-workload", kind, "-rate", str(rate), "-seconds", str(seconds)]
        with subprocess.Popen(cmd, stdout=raw, env=dict(os.environ, GOMAXPROCS="4")) as process:
            while process.poll() is None:
                status = (proc / "status").read_text()
                rss = max(rss, int(re.search(r"VmRSS:\s+(\d+)", status)[1]) * 1024)
                memory = max(memory, int((cgroup / "memory.current").read_text()))
                time.sleep(0.05)
            if process.returncode:
                raise RuntimeError(f"Load generator exited with {process.returncode}")
        cpu = usage() - before
        raw.seek(0)
        elapsed = int(raw.readline())
        with gzip.GzipFile(filename=dest, mode="wb", mtime=0) as compressed:
            shutil.copyfileobj(raw, compressed)
    return dict(elapsed_us=elapsed, cpu_us=cpu, rss_bytes=rss, memory_bytes=memory)


def schedule(rates, pilot, peak=False):
    if peak:
        return [("cold", rates[0], 1), ("sweep", rates[1], 2)]
    if pilot:
        return [("cold", rates[0], 1)] + [("sweep", r, 2) for r in rates] + [("sustained", rates[0], 20)]
    # Seed and measure the sustained workload before stressing the instance.
    return [("cold", rates[0], 1), ("sustained", rates[0], 20)] + [("sweep", r, 3) for r in rates]


def measure(work, output, net, tags, db, meta, pilot, peak, stacks):
    grid = PEAK if peak else PILOT if pilot else RATES
    output.mkdir(parents=True, exist_ok=False)
    (output / "environment.json").write_text(json.dumps(meta, indent=2) + "\n")
    with (output / "runs.jsonl").open("w") as records:
        for iteration in (1, 2):
            for kind, rates in grid.items():
                for stack in (stacks if iteration == 1 else list(reversed(stacks))):
                    sql(db, SEED)
                    with service(net, tags[stack]) as (name, port, ready):
                        for phase, rate, seconds in schedule(rates, pilot, peak):
                            if phase != "cold" and kind != "json":
                                sql(db, SEED)
                            stem = f"{kind}-{iteration}-{stack}-{phase}-{rate}"
                            print(stem, flush=True)
                            row = dict(stack=stack, iteration=iteration, kind=kind, phase=phase,
                                       rate=rate, seconds=seconds, ready_ms=ready, file=stem + ".csv.gz")
                            try:
                                row.update(sample(work, output / row["file"], name, port, kind, rate, seconds))
                            except Exception as error:
                                row["failure"] = str(error)
                                raise
                            finally:
                                print(json.dumps(row), file=records, flush=True)


def suite(work, output, check_only, pilot, peak, stacks=STACKS):
    if not check_only and output.exists():
        raise FileExistsError(f"Choose an unused output path, {output} already exists")
    compile_services(work)
    net = "tinox-707-" + uuid.uuid4().hex[:12]
    tags = {s: net + "-" + s for s in stacks}
    meta = {"images": {}, "stacks": stacks, "platform": platform.platform(), "go": run("go", "version"),
            "rust": run("rustc", "--version"),
            "tinox": run(COMPILER, "--version"), "revision": run("git", "rev-parse", "HEAD"),
            "cpu": re.search(r"model name\s+: (.*)", Path("/proc/cpuinfo").read_text())[1],
            "pilot": pilot, "peak": peak, "python": platform.python_version(),
            "deadline": "250 ms maximum queue delay, then 250 ms network timeout",
            "source_sha256": {str(p.relative_to(HERE)): hashlib.sha256(p.read_bytes()).hexdigest()
                              for p in sorted([HERE / "run.py", HERE / "dependencies.lock",
                                               *HERE.glob("go/**/*.go"), *HERE.glob("go/go.*"),
                                               *HERE.glob("rust/src/*.rs"), *HERE.glob("rust/Cargo.*"),
                                               *HERE.glob("tinox/src/*.tnx"), HERE / "tinox/tinox.toml"])},
            "load_sha256": hashlib.sha256((work / "load").read_bytes()).hexdigest(),
            "docker": docker("version", "-f", "{{.Server.Version}}"), "postgres": PG,
            "app_limits": APP, "db_limits": DB, "contracts": {}}
    with contextlib.ExitStack() as cleanup:
        for stack, tag in tags.items():
            meta["images"][stack] = package(work, stack, tag)
            cleanup.callback(docker, "image", "rm", tag)
        docker("network", "create", net)
        cleanup.callback(docker, "network", "rm", net)
        with container("--network", net, "--network-alias", "pg", *DB,
                       "-e", "POSTGRES_USER=bench", "-e", "POSTGRES_PASSWORD=bench", PG) as db:
            for _ in range(120):
                if subprocess.run(["docker", "exec", db, "pg_isready", "-h", "127.0.0.1", "-U", "bench"],
                                  stdout=subprocess.DEVNULL).returncode == 0:
                    break
                time.sleep(0.25)
            sql(db, SCHEMA)
            meta["database"] = sql(db, "SHOW server_version; SHOW synchronous_commit; SHOW fsync")
            for stack, tag in tags.items():
                with service(net, tag) as (name, port, ready):
                    verify(db, port)
                    print(stack, "contract passed", flush=True)
                    meta["contracts"][stack] = "passed"
            if not check_only:
                measure(work, output, net, tags, db, meta, pilot, peak, stacks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-only", action="store_true")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--pilot", action="store_true")
    group.add_argument("--peak", action="store_true")
    parser.add_argument("--out", type=Path, default=Path("local-run"))
    parser.add_argument("--stacks", default=",".join(STACKS), help="comma-separated subset of " + ",".join(STACKS))
    args = parser.parse_args()
    stacks = args.stacks.split(",")
    if not stacks or any(s not in STACKS for s in stacks) or len(set(stacks)) != len(stacks):
        parser.error("--stacks must name distinct members of " + ",".join(STACKS))
    with tempfile.TemporaryDirectory() as tmp:
        suite(Path(tmp), args.out, args.check_only, args.pilot, args.peak, stacks)
