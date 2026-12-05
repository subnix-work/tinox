# `@Blocking` keep-alive benchmark (issue #756)

Before/after measurements for handing an offloaded (`@Blocking`) connection back to its epoll worker after the
response, instead of closing it. Conclusions are limited to this workload and machine.

## What was measured

A CRUD REST service (`service/`: `@Blocking(10, 1000)` routes, Tinox ORM, PostgreSQL, pool of 10) under a closed-loop mixed load
(`loadgen_crud.py`): 50% `GET /api/items/:id`, 3% `GET /api/items` (about 1000 rows), 14% POST, 20% PUT, 13% DELETE; 1000 seeded
rows; keep-alive HTTP/1.1 clients. Cold phase 5 s straight after start, then a 15 s steady phase (the sweep uses 3 s + 10 s,
2 runs per point). The "before" binary is built from `origin/develop` (5739b893), the "after" binary from this change. Both
were built with the same compiler build settings and the same service source.

Root cause found by profiling the request path: `@Blocking` responses always carried `Connection: close`, so every request from
a keep-alive client paid a new TCP connect + accept + epoll registration + hand-off. Per-operation latency (one client,
sequential): `GET` 0.12 ms → 0.09 ms. Write requests (about 1.9 ms each) are dominated by the PostgreSQL commit (`fsync`), which is
why p95/p99 do not move.

## Environment

- AMD Ryzen 9 9950X3D 16-Core Processor, 32 threads, Linux 7.3.6 (Arch), other containers running on the host (noise).
- PostgreSQL 17 in Docker (bridge network, `synchronous_commit=on`, `fsync=on`), the service and the load generator on the host.
- Compiler 2.9.11 built from the same checkout; the service's `[database] url` is fixed at build time.

## Reproduce

```bash
cargo build --release --bin tinox
cd benchmarks/blocking_keepalive/service        # set [database] url in tinox.toml, create the table with init.sql
../../../target/release/tinox install && ../../../target/release/tinox build --release -o /tmp/svc
PGURL=postgresql://bench:bench@127.0.0.1:5432/bench python3 ../loadgen_crud.py /tmp/svc --workers 5 --runs 6 --json out.json
```

Build the "before" binary the same way from `origin/develop` and compare. Raw per-run rows are in `results/`
(`five_clients_before.json` / `five_clients_after.json`: 6 runs each; `sweep_*`: 2 runs per concurrency).

## Five clients (median of 6 runs, min–max in brackets)

| Metric | Before | After |
|---|---:|---:|
| steady p50 (ms) | 0.385 <sub>(0.37–0.44)</sub> | 0.31 <sub>(0.31–0.31)</sub> |
| steady p95 (ms) | 3.655 <sub>(3.59–4.4)</sub> | 3.62 <sub>(3.57–4.1)</sub> |
| steady p99 (ms) | 4.25 <sub>(3.77–8.65)</sub> | 4.53 <sub>(3.81–8.62)</sub> |
| cold-phase p99 (ms) | 3.825 <sub>(3.64–5.55)</sub> | 3.86 <sub>(3.49–6.35)</sub> |
| steady throughput (req/s) | 2972.7 <sub>(2706–3034.8)</sub> | 3020.4 <sub>(2747–3089.7)</sub> |
| errors | 0 <sub>(0–0)</sub> | 0 <sub>(0–1)</sub> |
| CPU per request (ms) | 0.053 <sub>(0.053–0.058)</sub> | 0.0535 <sub>(0.051–0.054)</sub> |
| peak RSS (MiB) | 67.6 <sub>(63.6–72)</sub> | 71.35 <sub>(65.9–75.2)</sub> |

## Load sweep (median of 2 runs, before → after)

| Clients | p50 (ms) | p99 (ms) | Throughput (req/s) | CPU/request (ms) | Errors |
|---:|---:|---:|---:|---:|---:|
| 1 | 0.445 → 0.43 | 2.12 → 2.195 | 990.15 → 1004.6 | 0.046 → 0.049 | 0 |
| 5 | 0.365 → 0.3 | 4.165 → 4.815 | 3072.85 → 3019.35 | 0.052 → 0.05 | 0 |
| 16 | 3.12 → 3.13 | 10.205 → 7.685 | 5600.25 → 6045.95 | 0.0715 → 0.0685 | 0 |
| 32 | 4.73 → 4.77 | 13.45 → 15.05 | 6260.2 → 6052.65 | 0.076 → 0.074 | 0 |
| 64 | 10.62 → 10.18 | 30.65 → 22.365 | 5749.45 → 6253.9 | 0.08 → 0.0775 | 0 |
| 128 | 21.955 → 21.42 | 45.535 → 47.09 | 6368.3 → 6285.2 | 0.0875 → 0.0865 | 0 |

## Reading the results

- p50 improves at light and moderate load (the case the issue describes); at saturation (about 6000 req/s, limited by the
  10-connection pool and PostgreSQL) throughput and latency are unchanged within run-to-run variation, so the saturation
  point is not merely moved.
- p99 and cold-phase p99 do **not** improve: the tail is the PostgreSQL commit of the write requests (about 2 ms per write
  plus scheduling noise), which the runtime cannot change. The p99 target of the issue (< 3.99 ms) is therefore not reached
  by this change alone; the five-client p99 varies between about 3.8 and 8.6 ms between runs of the same binary.
- The service itself issues two statements for `GET /api/items/:id` (`count()` then `first()`), three for `DELETE`. Using
  `first()` alone (it returns the default entity with `id == 0` for no row) removes a round trip per request; with that
  service change the five-client p50 was 0.26 ms (median of 6 runs; not part of this change, see the issue).
- **One error in 18 measured runs of the "after" binary** (a `400` on a POST in one of the six five-client runs; the
  sweep and the other runs had none). The same rare `400` on a POST was seen once with the unchanged build
  (before this change) in a separate Docker comparison. It did not reproduce in 3.5 million targeted requests with
  either binary (10 + 12 runs each at 5 and 32 clients), so its cause is not established and it is not attributed to
  this change; it needs its own issue with a reproducer.
