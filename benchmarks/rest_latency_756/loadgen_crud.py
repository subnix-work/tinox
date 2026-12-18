#!/usr/bin/env python3
"""Closed-loop mixed CRUD load for the /api/items service in ./service (issue #756).

usage: loadgen_crud.py BINARY [--workers 5] [--runs 3] [--cold 5] [--steady 15] [--json OUT]

Per run: truncate the table, start BINARY, seed 1000 rows, a cold phase, then a steady phase.
Mix: 50% GET id, 3% GET list, 14% POST, 20% PUT, 13% DELETE; keep-alive HTTP/1.1 clients, so a server that
closes the connection after each response makes the client reconnect (that cost is part of the latency).
Environment: PGURL (psql connection string, default postgresql://bench:bench@127.0.0.1:5432/bench).
Pure stdlib + the psql CLI."""
import argparse, http.client, json, multiprocessing as mp, os, random, socket, statistics, subprocess, threading, time

HOST, PORT = "127.0.0.1", 8080
PGURL = os.environ.get("PGURL", "postgresql://bench:bench@127.0.0.1:5432/bench")

def reset_db():
    subprocess.run(["psql", PGURL, "-qc", "TRUNCATE items RESTART IDENTITY"], check=True)

def payload(i):
    return {"name": f"item-{i}", "description": "load test item " + "x" * 40, "priceCents": 100 + i, "stock": i % 50}

def req(c, method, path, body=None):
    h = {"Content-Type": "application/json"} if body is not None else {}
    c.request(method, path, json.dumps(body) if body is not None else None, h)
    r = c.getresponse()
    return r.status, r.read()

def client(stop_at, seed, lat, errs):
    rnd = random.Random(seed); c = http.client.HTTPConnection(HOST, PORT, timeout=20); mine = []
    while time.perf_counter() < stop_at:
        x = rnd.random() * 100
        if x < 50: m, p, b, ok, op = "GET", f"/api/items/{rnd.randint(1, 1000)}", None, (200, 404), "get"
        elif x < 53: m, p, b, ok, op = "GET", "/api/items", None, (200,), "list"
        elif x < 67: m, p, b, ok, op = "POST", "/api/items", payload(rnd.randint(0, 9999)), (201,), "post"
        elif x < 87 and mine: m, p, b, ok, op = "PUT", f"/api/items/{rnd.choice(mine)}", payload(rnd.randint(0, 9999)), (200,), "put"
        elif mine: m, p, b, ok, op = "DELETE", f"/api/items/{mine.pop(rnd.randrange(len(mine)))}", None, (204,), "delete"
        else: m, p, b, ok, op = "GET", "/api/items/1", None, (200, 404), "get"
        t = time.perf_counter()
        try:
            s, data = req(c, m, p, b)
            if s not in ok:
                # The request is generated test data. Preserve enough detail to
                # distinguish a protocol rejection from a handler error (#848).
                errs.append(f"{m} {p} -> {s}, payload={b!r}, response={data[:200]!r}")
            elif op == "post": mine.append(json.loads(data)["id"])
        except Exception as e:
            errs.append(f"{m} {p}: {e}"); c.close(); c = http.client.HTTPConnection(HOST, PORT, timeout=20)
        lat.append((op, round((time.perf_counter() - t) * 1000000)))
    c.close()

def proc(stop_at, seed, n, q):
    lat, errs = [], []
    # Each process owns its client threads. A worker crash must invalidate the run.
    failures = []
    threading.excepthook = lambda args: failures.append(args.exc_value)
    ts = [threading.Thread(target=client, args=(stop_at, seed * 100 + i, lat, errs)) for i in range(n)]
    for thread in ts:
        thread.start()
    for thread in ts:
        thread.join()
    if failures:
        raise RuntimeError("load generator thread failed") from failures[0]
    q.put((lat, errs[:10], len(errs)))

def load(seconds, workers, seed, samples=None):
    procs = min(16, workers); per = max(1, workers // procs); q = mp.Queue(); stop_at = time.perf_counter() + seconds
    ps = [mp.Process(target=proc, args=(stop_at, seed * 10 + i, per + int(i < workers % procs), q))
          for i in range(procs)]
    t0 = time.perf_counter()
    for p in ps:
        p.start()
    try:
        res = [q.get(timeout=seconds + 30) for _ in ps]
    finally:
        for p in ps:
            p.join(2)
            if p.is_alive():
                p.kill()
                p.join()
    if any(p.exitcode for p in ps):
        raise RuntimeError("load generator worker failed")
    el = time.perf_counter() - t0
    lat = sorted(us for r in res for _, us in r[0])
    if samples is not None:
        for r in res:
            for op, us in r[0]:
                samples.setdefault(op, []).append(us)
    n = len(lat)
    pct = lambda f: lat[min(n - 1, int(n * f))] / 1000
    return {"requests": n, "errors": sum(r[2] for r in res), "elapsed_s": el,
            "error_samples": [e for r in res for e in r[1]][:10],
            "throughput_rps": round(n / el, 1), "p50_ms": pct(.5), "p95_ms": pct(.95), "p99_ms": pct(.99)}

def cpu_s(pid):
    f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

def rss_hwm_mib(pid):
    return next(int(l.split()[1]) for l in open(f"/proc/{pid}/status") if l.startswith("VmHWM:")) / 1024

if __name__ == "__main__":
    mp.set_start_method("fork")
    ap = argparse.ArgumentParser(); ap.add_argument("bin"); ap.add_argument("--workers", type=int, default=5)
    ap.add_argument("--runs", type=int, default=3); ap.add_argument("--cold", type=int, default=5)
    ap.add_argument("--steady", type=int, default=15); ap.add_argument("--json")
    a = ap.parse_args(); rows = []
    for _ in range(a.runs):
        reset_db(); p = subprocess.Popen([a.bin], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(500):
            try: socket.create_connection((HOST, PORT), 1).close(); break
            except OSError: time.sleep(.02)
        c = http.client.HTTPConnection(HOST, PORT, timeout=20)
        for i in range(1000): assert req(c, "POST", "/api/items", payload(i))[0] == 201
        c.close(); time.sleep(.5)
        cold = load(a.cold, a.workers, 1); c1 = cpu_s(p.pid); st = load(a.steady, a.workers, 2); c2 = cpu_s(p.pid)
        row = dict(cold_p99=cold["p99_ms"], p50=st["p50_ms"], p95=st["p95_ms"], p99=st["p99_ms"], rps=st["throughput_rps"],
                   err=cold["errors"] + st["errors"], cpu_ms_req=round((c2 - c1) * 1000 / st["requests"], 3), rss=round(rss_hwm_mib(p.pid), 1))
        p.terminate(); p.wait(); rows.append(row); print(row, flush=True)
    print("MEDIAN", {k: round(statistics.median(r[k] for r in rows), 3) for k in rows[0]})
    if a.json: json.dump(rows, open(a.json, "w"), indent=1)
