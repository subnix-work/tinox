# REST/PostgreSQL latency (issue #756)

See [the follow-up study](ROUND_TRIPS.md) for paired Docker runs with the original
10 + 20 second workload, per-operation samples and checks of the SQL query count.
The results below describe the earlier service at `033883b9`.

## Initial study

Three changes found by profiling the request path of a CRUD service (`service/`: `@Blocking(10, 1000)` routes, Tinox ORM,
PostgreSQL, pool of 10) under a closed-loop mixed load. Conclusions are limited to this workload and machine.

1. **Keep-alive for `@Blocking` routes.** Responses always carried `Connection: close`, so a keep-alive client paid a new TCP
   connect, accept, epoll registration and hand-off to the pool for every request. The pool thread now returns the connection to
   the epoll worker that owns it (`runtime/runtime.c`, `TinoxReturnQ`).
2. **PostgreSQL prepared statements.** The runtime used `PQexecParams`, so the server parsed and planned every statement every
   time. A text a pooled connection runs a second time is now prepared (`PQprepare`/`PQexecPrepared`). `TINOX_DB_PREPARE=0` turns it off.
3. **`count()` is `SELECT count(*)`.** It used to select every column of every matching row and count them in the program.

## Workload

`loadgen_crud.py`: 50% `GET /api/items/:id`, 3% `GET /api/items` (about 1000 rows), 14% POST, 20% PUT, 13% DELETE; 1000 seeded
rows; keep-alive HTTP/1.1 clients (a server that closes the connection makes the client reconnect, and that cost is in the latency).
Cold phase 5 s straight after start, then a 15 s steady phase (the sweep: 3 s + 10 s, 2 runs per point).
The service issues the statements its handlers ask for: `GET` = `count()` + `first()`, `PUT` = `count()` + `save()`, `DELETE` =
`count()` + `first()` + `delete()`, `POST` = one `INSERT ... RETURNING`. Write requests cost about 1.9 ms each, almost all of it the
PostgreSQL commit (`fsync`), measured with one client.

## Environment

- AMD Ryzen 9 9950X3D 16-Core Processor, 32 threads, Linux 7.3.6 (Arch). Other containers were running on the host, so absolute numbers carry noise.
- PostgreSQL 17 in Docker (bridge network, `synchronous_commit=on`, `fsync=on`); the service and the load generator run on the host.
- Compiler 2.9.11 built from the same checkout. "Before" is the unmodified `origin/develop` compiler and runtime (5739b893),
  "after" is this branch; the same service source, the same database, binaries run alternately (before, after, before, ...).

## Reproduce

```bash
cargo build --release --bin tinox
cd benchmarks/rest_latency_756/service      # set [database] url in tinox.toml; create the table with init.sql
../../../target/release/tinox install && ../../../target/release/tinox build --release -o /tmp/svc
PGURL=postgresql://bench:bench@127.0.0.1:5432/bench python3 ../loadgen_crud.py /tmp/svc --workers 5 --runs 6 --json out.json
```

Use the historical controller at `033883b9` for both builds and the compiler at `5739b893` for the reference. Raw per-run rows are in `results/`.

## Five clients (median of 6 runs, min–max in brackets)

| Metric | Before | After |
|---|---:|---:|
| steady p50 (ms) | 0.38 <sub>(0.37–0.39)</sub> | 0.23 <sub>(0.23–0.23)</sub> |
| steady p95 (ms) | 3.635 <sub>(3.6–3.7)</sub> | 3.64 <sub>(3.58–3.67)</sub> |
| steady p99 (ms) | 4.965 <sub>(4.08–7.02)</sub> | 4.035 <sub>(3.79–8.01)</sub> |
| cold-phase p99 (ms) | 3.865 <sub>(3.55–9.25)</sub> | 4.49 <sub>(3.48–9.89)</sub> |
| steady throughput (req/s) | 2979.35 <sub>(2923.6–3019.5)</sub> | 3055.95 <sub>(2909.1–3074.5)</sub> |
| errors (6 runs) | 0 <sub>(0–0)</sub> | 0 <sub>(0–0)</sub> |
| CPU per request (ms) | 0.053 <sub>(0.052–0.054)</sub> | 0.052 <sub>(0.051–0.053)</sub> |
| peak RSS (MiB) | 69.35 <sub>(64.2–71.4)</sub> | 72.25 <sub>(71.1–74.8)</sub> |

## Where the improvement comes from (five clients, 6 runs each)

| Build | p50 (ms) | p99 (ms) | req/s | CPU/request (ms) |
|---|---:|---:|---:|---:|
| origin/develop (5739b893) | 0.38 <sub>(0.37–0.39)</sub> | 4.965 | 2979.35 | 0.053 |
| + keep-alive for `@Blocking` | 0.31 <sub>(0.31–0.32)</sub> | 5.46 | 2988 | 0.053 |
| + prepared statements | 0.23 <sub>(0.22–0.23)</sub> | 4.015 | 3056.8 | 0.052 |
| + `count(*)` (= final) | 0.23 <sub>(0.23–0.23)</sub> | 4.795 | 3027.45 | 0.051 |

The stage rows were measured in two sessions (before/final and the three stages alternately); each pair was run interleaved.
`count(*)` does not move this workload (it counts at most one row); its effect is on large counts, see below.
One more run of "+ prepared statements" gave p50 0.23 ms (`stage2b_prepared_rerun.json`).

## Load sweep (median of 2 runs, before → after)

| Clients | p50 (ms) | p99 (ms) | Throughput (req/s) | CPU/request (ms) | Errors |
|---:|---:|---:|---:|---:|---:|
| 1 | 0.425 → 0.325 | 2.225 → 2.225 | 973.9 → 1011.95 | 0.0475 → 0.0485 | 0 |
| 5 | 0.355 → 0.215 | 4.02 → 4.615 | 3038.7 → 3083.75 | 0.0505 → 0.049 | 0 |
| 16 | 3.035 → 3.215 | 10.035 → 7.915 | 5703.65 → 6034.65 | 0.071 → 0.065 | 0 |
| 32 | 4.83 → 4.955 | 13.9 → 13.94 | 6113.4 → 6175 | 0.076 → 0.074 | 0 |
| 64 | 10.25 → 10.335 | 23.33 → 23.3 | 6208.75 → 6089.4 | 0.0805 → 0.077 | 0 |
| 128 | 22.105 → 21.765 | 50.335 → 47.595 | 6115.9 → 6234.35 | 0.0885 → 0.085 | 0 |

## `count()` on a large result

20 x `DB::of(Item).filter(x => x.stock < 50).count()` over 200,000 matching rows: 0.67 s and 41 MiB RSS before, 0.16 s and
10 MiB after (`results/count_microbenchmark.txt`).

## Reading the results

- p50 drops from 0.38 to 0.23 ms and steady throughput rises from about 2980 to 3056 req/s at five clients, with no errors and
  unchanged CPU per request. Both of the issue's targets for p50 (< 0.29 ms) and throughput (> 2974 req/s) are met on this setup.
- Steady p99 is dominated by the PostgreSQL commit of the write requests. After the change five of six runs are 3.79–4.09 ms and
  one is 8.0 ms (before: 4.1–7.0 ms); the median is 4.04 ms. That is at, not reliably below, the issue's 3.99 ms target.
- Cold-phase p99 shows the same spread in every group (minimum about 3.5 ms, occasional 5–10 ms outliers); no systematic change.
- Across the load sweep the saturation point (about 6000 req/s, limited by the 10-connection pool and PostgreSQL) does not move,
  and nothing regresses beyond run-to-run variation, so the lower latency is not bought with lower capacity.
- **Behaviour change to be aware of:** prepared statements are on by default for PostgreSQL. Behind a transaction-pooling proxy
  (pgbouncer) set `TINOX_DB_PREPARE=0`. A schema change that alters a result type under a running program is retried once
  outside transactions; inside a transaction the server's error is reported as before the change.
- **Not isolated:** one `400` on a POST appeared in one of about 18 runs of an earlier build of this branch, and once in a separate
  Docker comparison with the unchanged build. It did not reproduce in 3.5 million targeted requests, and none of the runs above
  had an error. Its cause is not established; it needs its own issue with a reproducer.
- Remaining client-visible cost in this service is its own query pattern (`count()` before every `first()`/`save()`); using
  `first()` alone (it returns the default entity with `id == 0` for no row) saves one round trip per request.
