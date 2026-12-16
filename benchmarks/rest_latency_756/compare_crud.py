"""Run #756 against a disposable PostgreSQL 17 and fresh application containers."""
import argparse
import contextlib
from concurrent.futures import ThreadPoolExecutor
import gzip
import hashlib
import http.client
import json
import multiprocessing
import os
from pathlib import Path
import platform
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import uuid

import loadgen_crud as load

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE.parent / "cross_stack"))
from run import container, docker, package, sql

BASE = "219ef1cab66a3211a38e9e02f4f9d100a6260409"
POSTGRES = "postgres@sha256:a63c1ea3f6a3a5a1621f97d2aba3b30faecfab4224c1b0000cc85ced57bb1939"
COMPILER = ROOT / "target/release/tinox"


def address(name):
    return docker("inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name)


def build(root, variant, db, image, candidate):
    service = root / "project"
    shutil.copytree(HERE / "service", service, ignore=shutil.ignore_patterns("tinox.lock", ".tinox"))
    controller = service / "src/ItemController.tnx"
    if variant == "before":
        original = "benchmarks/rest_latency_756/service/src/ItemController.tnx"
        controller.write_bytes(subprocess.check_output(["git", "show", f"{BASE}:{original}"], cwd=ROOT))
    elif candidate:
        shutil.copyfile(candidate, controller)
    manifest = service / "tinox.toml"
    source = manifest.read_text()
    assert source.count("127.0.0.1:5432") == 1
    manifest.write_text(source.replace("127.0.0.1:5432", f"{address(db)}:5432"))
    (root / "tinox").mkdir()
    subprocess.run([COMPILER, "install"], cwd=service, check=True)
    subprocess.run([COMPILER, "build", "--release", "-o", service / "app"], cwd=service,
                   env=dict(os.environ, TINOX_PORT="8080", TINOX_TLS="0", TINOX_HTTP3="0"), check=True)
    shutil.move(service / "app", root / "tinox/app")
    return dict(package(root, "tinox", image), lock=(service / "tinox.lock").read_text(),
                controller_sha256=hashlib.sha256(controller.read_bytes()).hexdigest())


def verify(conn, db):
    path = "/api/items"
    item = dict(load.payload(5), name="owner's café", description='a"b\\c')
    for method, tail, body, status, expected in [
        ("GET", "", None, 200, []),
        ("GET", "/1", None, 404, None),
        ("PUT", "/1", item, 404, None),
        ("DELETE", "/1", None, 404, None),
        ("POST", "", dict(item, id=42), 201, dict(item, id=1)),
        ("GET", "/1", None, 200, dict(item, id=1)),
        ("PUT", "/1", dict(load.payload(9), id=17), 200, dict(load.payload(9), id=1)),
        ("GET", "", None, 200, [dict(load.payload(9), id=1)]),
        ("DELETE", "/1", None, 204, None),
        ("GET", "/1", None, 404, None),
    ]:
        code, raw = load.req(conn, method, path + tail, body)
        assert code == status and (json.loads(raw) == expected if expected is not None else not raw), (method, tail, code, raw[:200])
    assert sql(db, "SELECT count(*) FROM items") == "0"
    sql(db, "INSERT INTO items (id,name,price_cents,stock) VALUES (100,'last',1,0),(0,'first',2,3)")
    code, raw = load.req(conn, "GET", "/api/items/0")
    assert code == 200 and json.loads(raw) == dict(id=0, name="first", description="", priceCents=2, stock=3)
    code, raw = load.req(conn, "GET", "/api/items")
    assert code == 200 and [x["id"] for x in json.loads(raw)] == [0, 100]


def verify_atomic_writes(conn, db):
    # The preceding fixture leaves both id 0 and id 100 in the database.
    status, raw = load.req(conn, "PUT", "/api/items/0", dict(load.payload(2), id=100))
    assert status == 200 and json.loads(raw) == dict(load.payload(2), id=0)
    assert sql(db, "SELECT name FROM items WHERE id=0") == "item-2"
    assert load.req(conn, "DELETE", "/api/items/0") == (204, b"")
    assert sql(db, "SELECT id FROM items") == "100"

    def remove(start, path):
        with contextlib.closing(http.client.HTTPConnection(load.HOST, 8080, timeout=10)) as other:
            start.wait(timeout=10)
            return load.req(other, "DELETE", path)

    with ThreadPoolExecutor(max_workers=2) as pool:
        for i in range(25):
            status, raw = load.req(conn, "POST", "/api/items", load.payload(i))
            assert status == 201
            path = "/api/items/" + str(json.loads(raw)["id"])
            start = threading.Barrier(2)
            pair = [pool.submit(remove, start, path) for _ in range(2)]
            assert sorted(f.result() for f in pair) == [(204, b""), (404, b"")]
    assert sql(db, "SELECT id FROM items") == "100"


def trial(net, db, image, dest, tag, clients, cold, steady, profile):
    reset = "TRUNCATE items RESTART IDENTITY"
    sql(db, reset)
    with container("--network", net, image) as name:
        pid = docker("inspect", "-f", "{{.State.Pid}}", name)
        load.HOST = address(name)
        for _ in range(500):
            try:
                socket.create_connection((load.HOST, 8080), .2).close()
                break
            except OSError:
                time.sleep(.02)
        else:
            raise TimeoutError("Application did not listen on port 8080")
        with contextlib.closing(http.client.HTTPConnection(load.HOST, 8080, timeout=10)) as conn:
            verify(conn, db)
            if not clients:
                verify_atomic_writes(conn, db)
                return
            sql(db, reset)
            for i in range(1000):
                status, raw = load.req(conn, "POST", "/api/items", load.payload(i))
                assert status == 201 and json.loads(raw) == dict(load.payload(i), id=i+1)
        time.sleep(1)
        if profile:
            sql(db, "SELECT pg_stat_reset_shared('wal')")
        result = dict(tag=tag, clients=clients)
        for phase, duration, seed in [("cold", cold, 1), ("steady", steady, 2)]:
            if profile:
                sql(db, "SELECT pg_stat_statements_reset()")
            samples = {}
            cpu = load.cpu_s(pid)
            row = load.load(duration, clients, seed, samples)
            row["cpu_ms_req"] = (load.cpu_s(pid) - cpu) * 1000 / row["requests"]
            row["peak_rss_mib"] = load.rss_hwm_mib(pid)
            if profile:
                row["sql"] = sql(db, """SELECT calls, rows, round(total_exec_time::numeric, 2), query
                    FROM pg_stat_statements WHERE query ILIKE '%items%' ORDER BY calls DESC""").splitlines()
            (dest / f"{tag}-{phase}.json.gz").write_bytes(gzip.compress(json.dumps(samples).encode(), mtime=0))
            result[phase] = row
    if profile:
        # Disconnect the application first so PostgreSQL flushes backend stats.
        result["wal"] = json.loads(sql(db, """
            SELECT json_build_object('method', current_setting('wal_sync_method'),
                    'writes', wal_write, 'syncs', wal_sync, 'write_ms', wal_write_time,
                    'sync_ms', wal_sync_time) FROM pg_stat_wal
        """))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dest", type=Path)
    parser.add_argument("--candidate", type=Path, help="Override the after build's ItemController.tnx")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--profile", choices=["before", "after"])
    parser.add_argument("--rounds", type=int, default=3)
    mode.add_argument("--sweep", action="store_true")
    mode.add_argument("--verify-only", action="store_true", help="Check candidate atomic writes without timing")
    args = parser.parse_args()
    if not __debug__ or args.rounds < 1:
        parser.error("Enable assertions and select at least one round")
    args.dest.mkdir(parents=True)
    net = "tinox-756-" + uuid.uuid4().hex[:12]
    report = dict(base=BASE, kernel=platform.release(), machine=platform.machine(),
                  cpu=next(line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                           if line.startswith("model name")),
                  cpus=len(os.sched_getaffinity(0)), docker=docker("version", "-f", "{{.Server.Version}}"),
                  postgres=POSTGRES, compiler=subprocess.check_output([COMPILER, "--version"], text=True).strip(),
                  images={}, runs=[])
    with contextlib.ExitStack() as cleanup:
        docker("network", "create", net)
        cleanup.callback(docker, "network", "rm", net)
        options = ["-c", "shared_preload_libraries=pg_stat_statements",
                   "-c", "track_wal_io_timing=on"] if args.profile else []
        db = cleanup.enter_context(container("--network", net, "-e", "POSTGRES_USER=bench",
                                             "-e", "POSTGRES_PASSWORD=bench", POSTGRES, *options))
        for _ in range(120):
            if subprocess.run(["docker", "exec", db, "pg_isready", "-h", "127.0.0.1", "-U", "bench"],
                              stdout=subprocess.DEVNULL).returncode == 0:
                break
            time.sleep(.25)
        else:
            raise TimeoutError("PostgreSQL did not become ready")
        sql(db, (HERE / "service/init.sql").read_text())
        if args.profile:
            sql(db, "CREATE EXTENSION pg_stat_statements")
        report["settings"] = sql(db, "SELECT version(), current_setting('fsync'), current_setting('synchronous_commit')")
        variants = [args.profile] if args.profile else ["before", "after"]
        if args.verify_only:
            variants = ["after"]
        for variant in variants:
            image = net + "-" + variant
            work = Path(cleanup.enter_context(tempfile.TemporaryDirectory()))
            report["images"][variant] = build(work, variant, db, image, args.candidate)
            cleanup.callback(docker, "image", "rm", image)
        if args.verify_only:
            trial(net, db, net + "-after", args.dest, "after", 0, 0, 0, None)
            print("CRUD contract, id zero and 25 concurrent DELETE pairs passed")
            return
        schedule = [(1, 2, 6), (16, 2, 6), (32, 2, 6)] if args.sweep else [(5, 10, 20)]
        if args.profile:
            schedule = [(5, 3, 6)]
        if not args.profile:
            assert report["images"]["before"]["lock"] == report["images"]["after"]["lock"]
        for clients, cold, steady in schedule:
            for i in range(args.rounds):
                for variant in (variants if i % 2 == 0 else variants[::-1]):
                    tag = f"{variant}-{clients}-{i}"
                    result = trial(net, db, net + "-" + variant, args.dest, tag, clients, cold, steady, args.profile)
                    report["runs"].append(result)
                    (args.dest / "report.json").write_text(json.dumps(report, indent=2) + "\n")
                    print(tag, result["steady"], flush=True)
                    if result["cold"]["errors"] or result["steady"]["errors"]:
                        raise RuntimeError("request error, see report")


if __name__ == "__main__":
    multiprocessing.set_start_method("fork")
    main()
