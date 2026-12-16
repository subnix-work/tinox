"""Exercise Tinox-UI with independent WebSocket clients on Linux (#710)."""
import argparse
import asyncio
import json
import os
import platform
import secrets
import shutil
import socket
import subprocess
import tempfile
import time
from contextlib import asynccontextmanager
from pathlib import Path

import websockets
from websockets.exceptions import ConnectionClosed

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
LIMIT = 16
ENV = dict(TINOX_MAX_WS_CONNECTIONS=str(LIMIT), TINOX_QUEUE_WAIT_MS="0",
           TINOX_MAX_CONNECTIONS="64", TINOX_MAX_TASKS="64", TINOX_HTTP_WORKERS="2",
           TINOX_GC="tinox")


def build(compiler, project):
    shutil.copy(ROOT / "examples/tinox_ui_routed_demo/tinox.toml", project)
    shutil.copy(HERE / "fixture/Main.tnx", project)
    subprocess.run([compiler, "install"], cwd=project, check=True, timeout=90)
    # Annotation ports must be literals. Reserve both through compilation.
    with socket.socket() as http, socket.socket() as ws:
        for sock in (http, ws):
            sock.bind(("0.0.0.0", 0))
        ports = (http.getsockname()[1], ws.getsockname()[1])
        src = (HERE / "fixture/SessionApp.tnx").read_text()
        assert src.count("@TinoxUIApp(0, 0)") == 1
        (project / "SessionApp.tnx").write_text(src.replace("@TinoxUIApp(0, 0)", f"@TinoxUIApp{ports}"))
        subprocess.run([compiler, "build", "--release", "Main.tnx", "-o", "app"],
                       cwd=project, env={**os.environ, **ENV}, check=True, timeout=120)
    return ports[1]


def connect(uri, **kwargs):
    return websockets.connect(uri, proxy=None, compression=None, ping_interval=None,
                              open_timeout=3, close_timeout=1, **kwargs)


async def receive(ws):
    return json.loads(await asyncio.wait_for(ws.recv(), 3))


async def init(ws):
    await ws.send("/")
    message = await receive(ws)
    assert message["kind"] == "init"
    nodes = message["root"]["children"]
    assert nodes[1]["text"] == "count=0"
    return {node["text"]: node["id"] for node in nodes if node["type"] in ("Link", "Button")}


async def send(ws, widget, value=""):
    await ws.send(json.dumps(dict(kind="event", id=widget, value=value)))


async def patch(ws):
    message = await receive(ws)
    assert message["kind"] == "patch"
    return message["ops"]


async def increment(ws, widget, count):
    await send(ws, widget)
    ops = await patch(ws)
    assert len(ops) == 1 and ops[0]["text"] == f"count={count}"


async def relay(source, target):
    async for msg in source:
        await target.send(msg)


@asynccontextmanager
async def gateway(uri):
    # Test-only identity boundary. Each live ticket opens one independent
    # upstream per browser connection. Expiration also closes live sessions.
    tickets = {secrets.token_urlsafe(): asyncio.Event() for _ in range(2)}

    async def route(client):
        expiry = tickets.get(client.request.headers.get("Authorization"))
        if expiry is None or expiry.is_set():
            await client.close(1008)
            return
        async with connect(uri) as server:
            tasks = [asyncio.create_task(coro) for coro in
                     (relay(client, server), relay(server, client), expiry.wait())]
            try:
                await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
            finally:
                for task in tasks:
                    task.cancel()
                outcomes = await asyncio.gather(*tasks, return_exceptions=True)
                for result in outcomes:
                    if isinstance(result, Exception) and not isinstance(result, ConnectionClosed):
                        raise result
                if expiry.is_set():
                    await client.close(1008)

    async with websockets.serve(route, "127.0.0.1", 0, ping_interval=None, close_timeout=1) as server:
        endpoint = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/__tinoxui"
        yield lambda key: connect(endpoint, additional_headers={"Authorization": key}), tickets


async def denied(ws):
    try:
        await asyncio.wait_for(ws.recv(), 3)
    except ConnectionClosed:
        assert ws.close_code == 1008
    else:
        raise AssertionError("An expired or unknown ticket received data")


async def isolation(uri):
    async with gateway(uri) as (browser, tickets):
        first, second = tickets
        async with browser(secrets.token_urlsafe()) as unknown:
            await denied(unknown)
        async with browser(first) as a, browser(first) as tab, browser(second) as b:
            x, y, z = await asyncio.gather(init(a), init(tab), init(b))
            assert x == y == z  # repeated component IDs are connection-local
            await increment(b, z["Increment"], 1)
            for n in range(1, 5):
                await asyncio.gather(increment(a, x["Increment"], n),
                                     increment(b, z["Increment"], n + 1))
            await increment(tab, y["Increment"], 1)
            await send(a, x["Away"], "/away")
            away = await patch(a)
            assert any(op["op"] == "remove" and op["id"] == x["Increment"] for op in away)
            # Ordered barrier: the stale event must cause neither a patch nor a hidden click.
            await send(a, x["Increment"])
            await send(a, x["Away"], "/")
            home = await patch(a)
            nodes = [op["node"] for op in home if op["op"] in ("replace", "insert")]
            assert any(node["text"] == "count=4" for node in nodes)
            fresh = next(node["id"] for node in nodes if node["text"] == "Increment")
            assert fresh != x["Increment"]
            await increment(a, fresh, 5)
            await increment(b, z["Increment"], 6)
            await tab.close()
            async with browser(first) as again:
                new = await init(again)
                # IDs can be reused after a reconnect. An old ID now addresses the
                # new handler and cannot recover the old connection's count.
                assert new["Increment"] == y["Increment"]
                await increment(again, y["Increment"], 1)
                tickets[first].set()
                await asyncio.gather(denied(a), denied(again))
            async with browser(first) as expired:
                await denied(expired)
            await increment(b, z["Increment"], 7)


def process_stats(pid, port):
    root = Path("/proc") / str(pid)
    status = (root / "status").read_text().splitlines()
    metrics = {line.split(":")[0]: int(line.split()[1]) for line in status
               if line.startswith(("VmRSS:", "Threads:"))}
    # Linux TCP send queues are bytes, not a count of UI updates.
    queues = [int(cols[4].split(":")[0], 16)
              for line in (root / "net/tcp").read_text().splitlines()[1:]
              if (cols := line.split())[3] == "01" and int(cols[1].split(":")[1], 16) == port]
    return dict(rss_kib=metrics["VmRSS"], threads=metrics["Threads"],
                tcp_send_bytes=sum(queues), established=len(queues))


async def capacity(uri, pid, port):
    records = []
    async with connect(uri) as monitor:
        controls = await init(monitor)

        async def sample(stage, count):
            start = time.monotonic()
            while True:
                await send(monitor, controls["Sample"])
                ops = await patch(monitor)
                _, used, data = ops[0]["text"].split("|")
                limits = json.loads(data)
                system = process_stats(pid, port)
                assert limits["maxWebsocketConnections"] == LIMIT and limits["queueWaitMs"] == 0
                elapsed = time.monotonic() - start
                assert elapsed < 3, (stage, count, limits, system)
                workers_done = stage != "cleanup" or system["threads"] == records[0]["threads"]
                if workers_done and limits["websocketConnectionsActive"] == system["established"] == count:
                    records.append(dict(stage=stage, heap_after_gc=int(used), limits=limits,
                                        observed_ms=elapsed * 1000, **system))
                    return limits
                await asyncio.sleep(.02)

        # Idle beyond the five-second HTTP handshake guard without a heartbeat.
        await asyncio.sleep(6)
        before = await sample("baseline", 1)
        clients = []
        try:
            for n in (4, 8, LIMIT):
                while len(clients) + 1 < n:
                    ws = await connect(uri, max_queue=1)
                    clients.append(ws)
                    buttons = await init(ws)
                await sample("steady", n)
            async with connect(uri) as extra:
                try:
                    await extra.send("/")
                    await receive(extra)
                except ConnectionClosed:
                    pass
                else:
                    raise AssertionError("Over-budget session was served")
            after = await sample("rejected", LIMIT)
            assert after["websocketConnectionsRejected"] == before["websocketConnectionsRejected"] + 1
            # Hold back reads from one client while a second continues to receive patches.
            slow = clients[-1]
            await send(slow, buttons["Expand"])
            for _ in range(64):
                await send(slow, buttons["Increment"])
            await asyncio.sleep(.1)
            await increment(monitor, controls["Increment"], 1)
            await sample("slow", LIMIT)
            assert records[-1]["tcp_send_bytes"] > 0
            for i in range(65):
                ops = await patch(slow)
                assert ops[0]["text"] == f"count={i}" + "x" * 16384
            await asyncio.sleep(.1)
            await sample("drained", LIMIT)
            assert records[-1]["tcp_send_bytes"] < records[-2]["tcp_send_bytes"]
        finally:
            closed_at = time.monotonic()
            await asyncio.gather(*(client.close() for client in clients))
        await sample("cleanup", 1)
        records[-1]["close_to_cleanup_ms"] = (time.monotonic() - closed_at) * 1000
        assert records[-1]["close_to_cleanup_ms"] < 3000
        # Also lose a transport without sending a WebSocket close frame.
        lost = await connect(uri)
        await init(lost)
        lost.transport.abort()
        await lost.wait_closed()
        await sample("transport_loss", 1)
        for _ in range(16):
            async with connect(uri) as replacement:
                ids = await init(replacement)
                await increment(replacement, ids["Increment"], 1)
        await sample("reconnected", 1)
    return records


async def run(project, port, repeats):
    uri = f"ws://127.0.0.1:{port}/__tinoxui"
    with subprocess.Popen([project / "app"], cwd=project, env={**os.environ, **ENV},
                          stdout=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 5
            while True:
                assert proc.poll() is None
                try:
                    async with connect(uri) as ws:
                        await init(ws)
                    break
                except ConnectionRefusedError:
                    if time.monotonic() >= deadline:
                        raise
                    await asyncio.sleep(.03)
            for _ in range(repeats):
                await isolation(uri)
            return await capacity(uri, proc.pid, port)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--repeats", type=int, default=20)
    args = parser.parse_args()
    if not __debug__ or args.repeats < 1:
        raise SystemExit("Require assertions and at least one repetition")
    compiler = args.compiler.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp)
        port = build(compiler, project)
        samples = [asyncio.run(asyncio.wait_for(run(project, port, args.repeats), 120))
                   for _ in range(3)]
        result = dict(revision=subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
                      compiler=subprocess.check_output([compiler, "--version"], text=True).strip(),
                      kernel=platform.release(), machine=platform.machine(), cpus=len(os.sched_getaffinity(0)),
                      cpu=next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                                if line.startswith("model name")), platform.machine()),
                      python=platform.python_version(), websockets=websockets.__version__,
                      settings=ENV, lock=(project / "tinox.lock").read_text(),
                      isolation_runs_per_process=args.repeats, processes=samples)
        args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
