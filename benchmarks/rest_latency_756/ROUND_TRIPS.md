# PostgreSQL CRUD follow-up to #756

**Decision: keep #756 open.** Ordered JSON aggregation met the median p50
and throughput thresholds but missed the steady p99 target. The lower
application CPU excludes database work. The original controller also
produced one intermittent HTTP 400, tracked in #848. Keep these changes
experimental pending a reliable improvement.

## Method

The reference is the service at `219ef1ca`, which already includes the runtime
changes described in [the first study](README.md). Both builds use the same
compiler and runtime. Only the benchmark controller changes. This measures a
particular application pattern, with no implication for other Tinox workloads.

- Linux 7.3.8-arch1-1, AMD Ryzen 9 9950X3D, 32 logical CPUs, Docker 29.10.2,
  Tinox 2.9.11 Release, HTTP/1.1 without TLS. Separate application and PostgreSQL
  17.11 containers on a private bridge. No CPU or memory quota, host Python clients
  connecting directly to the application IP. Shared host and storage, no isolation
  from background load. PostgreSQL uses its normal data volume, fsync and
  synchronous_commit on. No changes to the pool of ten or the blocking workers.
- Same schema, seed, payloads, random seeds, operation mix, timeouts and phase
  lengths as the five-client comparison in the issue. Each trial starts a fresh
  service, exercises the contract, truncates and restarts the sequence, inserts
  1,000 items via HTTP and waits one second. Cold means the next 10 seconds of
  requests. Steady is the following 20 seconds. Four pairs, ordered AB BA AB BA.
  Each experiment uses one fresh database for both builds. The sweep uses two
  pairs per client count and shorter phases (2 + 6 seconds).
- Each client waits for the response before sending another request. A stalled
  client therefore reduces the offered load. GET by id 50%, ordered list 3%,
  POST 14%, PUT 20%, DELETE 13%. Clients update and delete only their own
  creations. They fall back to a read when they have none. The list grows
  during a trial. As in the original comparison, timed reads accept 200 or
  404 for individual ids. Timed checks cover statuses, exceptions and parsing
  generated ids. Full response and database checks run outside timing.
- Per-operation samples are client microseconds in compressed JSON, grouped
  without global request ordering. Percentile index is floor(p × count) in the
  sorted zero-based array. Throughput includes client process startup and join.
  CPU uses application process user plus system ticks divided by requests,
  excluding database and clients. RSS is the process high-water mark including
  seeding. These differ from cgroup CPU and sampled RSS. Treat historical
  numbers as targets only. No competing framework was remeasured.
- Each [report](results/round_trips/) includes image and dependency hashes,
  environment, durations, counts, errors and phase summaries. Service packaging
  uses the x86-64 glibc helper from #707. Reproduction requires Linux, Docker
  with direct bridge access, readable host /proc, the base Git object and
  access to Tinox dependencies. Use fresh output paths.

## One SQL statement per request

The initial 3 + 6 second diagnostic runs used pg_stat_statements. In steady
state the reference issued 36,365 statements for 18,574 requests, including
15,423 existence checks. GET by primary key can instead use the empty or
single-element result of one ORM query. A real id of zero remains valid. PUT
and DELETE use bound values and RETURNING to check existence in the same
statement as the mutation. PUT uses the path id. POST and the ordered ORM
list are unchanged. The new profile had 14,756 statements for 14,756 requests.
GET-by-id median fell from 110 to 93 µs. Writes accounted for 185/186 and
148/148 samples at or above the respective steady p99. Overall p99 in those
short runs was 3.826 and 9.859 ms. They used separate databases and include
instrumentation, so the acceptance comparison below uses fresh paired trials.

### Five clients

Medians across four runs with min–max. No errors in 712,731 timed requests
across both builds and both phases.

| Metric | Reference | One statement |
|---|---:|---:|
| Cold p99, ms | 4.231 (3.769–9.103) | 3.959 (3.704–4.512) |
| Steady p50, ms | 0.261 (0.229–0.268) | 0.230 (0.201–0.247) |
| Steady p99, ms | 4.8435 (4.234–5.646) | 6.9705 (3.854–8.575) |
| Requests/s | 2,982.9 (2,960.8–3,005.5) | 2,905.0 (2,779.6–3,022.5) |
| CPU ms/request | 0.05790 (0.05471–0.05821) | 0.05664 (0.05490–0.06003) |
| Peak RSS, MiB | 90.10 (88.30–97.77) | 106.79 (102.48–112.11) |

Only one candidate run met all steady targets. Removing redundant queries
improved median latency and removed the race between the existence check and
the write. The higher RSS, weaker throughput and worse p99 prevent a general
performance recommendation. Writes accounted for 2,211/2,329 candidate
requests at or above their run's p99, including ties.

### Sweep

Two-run medians per build. All phases completed with zero reported errors.

| Clients | Build | Cold p99 ms | Steady p50 ms | Steady p99 ms | Req/s | CPU ms/req | Peak MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1 | Reference | 3.703 | 0.309 | 3.098 | 1007 | 0.0546 | 46.9 |
| 1 | One statement | 2.083 | 0.258 | 2.161 | 1026 | 0.0464 | 48.6 |
| 16 | Reference | 6.949 | 3.223 | 7.475 | 6068 | 0.0637 | 75.9 |
| 16 | One statement | 6.786 | 3.032 | 7.563 | 6107 | 0.0597 | 80.7 |
| 32 | Reference | 13.409 | 4.884 | 14.543 | 6116 | 0.0713 | 80.3 |
| 32 | One statement | 10.473 | 4.995 | 10.590 | 6320 | 0.0637 | 85.5 |

Throughput flattens near 6k req/s in both builds. At 32 clients the
candidate has lower p99 but slightly higher p50. With only two rounds per
point the magnitude of the change is uncertain.

## Write cost

A second diagnostic pair added PostgreSQL WAL I/O timing. The reference
reported 5,149 fdatasync calls taking 9,012.8 ms in aggregate (1.750 ms
mean), the candidate 5,652 taking 9,812.5 ms (1.736 ms mean). WAL writes
themselves took 27.0 and 29.1 ms in aggregate. The database-wide counters
are reset after seeding and sampled after closing the application. Backend
statistics can be published late and include work from the previous phase.
Several writes may share a sync. These figures support investigating storage
latency, but cannot attribute an individual HTTP outlier to fsync. In those
two short profiles steady p99 was 3.794 and 3.860 ms respectively.

## Ordered JSON aggregation

This second candidate keeps the one-statement writes and GET by id. It
aggregates an ordered subquery into a single JSON array in PostgreSQL. The
query explicitly orders by id, aliases priceCents and returns [] on empty
input. It avoids per-item materialization in Tinox. The short profile shows
a cost transfer to PostgreSQL. The list statement averaged 0.933 ms
(401.20 ms / 430 calls), compared with 0.328 ms for the ORM list in the
one-statement WAL profile. The aggregate profile averaged 2.126 ms per
WAL sync. All 140 samples at or above 9.753 ms steady p99 were writes.

The first two pairs stopped on an unexpected HTTP 400 for a PUT in the
**reference** service (one of 55,208 steady requests in before-5-1).
See [#848](https://github.com/subnix-work/tinox/issues/848). The earlier
POST observation in the first study may have a different cause. HTTP
framing, argument binding and DTO validation can all produce a 400. That
run only logged the status. The driver now records the generated input and
up to 200 response bytes for an unexpected status. Both pairs, including
the failed request, are retained in `aggregate-first`. A separate two-pair
run uses a fresh database and the same schedule. No request is retried.

### Five clients

Four runs per build across both series, 706,598 total requests.

| Metric | Reference | Ordered aggregation |
|---|---:|---:|
| Cold p99, ms | 4.4475 (3.817–5.634) | 3.992 (3.808–8.880) |
| Steady p50, ms | 0.2555 (0.233–0.278) | 0.2245 (0.186–0.229) |
| Steady p99, ms | 6.1725 (4.020–8.262) | 4.0475 (3.718–8.336) |
| Requests/s | 2,874.6 (2,730.6–3,036.1) | 2,976.3 (2,785.5–3,053.4) |
| CPU ms/request | 0.05783 (0.05465–0.06101) | 0.02888 (0.02749–0.03015) |
| Peak RSS, MiB | 90.88 (85.21–95.88) | 100.74 (98.27–103.40) |
| Errors / requests | 1 / 352,815 | 0 / 353,783 |

The aggregate candidate is below 0.29 ms p50 in every trial. Median cold
p99 is below the historical 5.80 ms, though one run reached 8.88 ms.
Median throughput exceeds 2,974 req/s by only 2.3 req/s. Two runs missed
that threshold. Steady p99 exceeds 3.99 ms in three runs out of four.
Writes account for 2,344/2,365 requests at or above the per-run p99.
A useful next experiment would align per-request service timings with
database commit waits and GC pauses, without changing durability. The
raw samples here cannot separate those effects.

### Sweep with ordered aggregation

Two-run medians per build. All phases completed with zero reported errors.

| Clients | Build | Cold p99 ms | Steady p50 ms | Steady p99 ms | Req/s | CPU ms/req | Peak MiB |
|---:|---|---:|---:|---:|---:|---:|---:|
| 1 | Reference | 2.142 | 0.297 | 2.193 | 984 | 0.0508 | 46.5 |
| 1 | Ordered aggregation | 2.170 | 0.250 | 2.537 | 1045 | 0.0327 | 46.0 |
| 16 | Reference | 8.749 | 3.148 | 7.067 | 6276 | 0.0655 | 76.0 |
| 16 | Ordered aggregation | 6.537 | 2.523 | 10.986 | 5375 | 0.0327 | 65.8 |
| 32 | Reference | 13.075 | 4.984 | 14.167 | 6107 | 0.0713 | 82.0 |
| 32 | Ordered aggregation | 10.764 | 5.032 | 11.535 | 6297 | 0.0325 | 73.1 |

At 16 clients the aggregate trials diverged (4,487–6,262 req/s, p99
6.769–15.202 ms). At 32 clients both builds exceeded 6,000 req/s.
Two short trials cannot establish a capacity improvement or exclude a
regression at intermediate load.

## Reproduction and validation

From the repository root, with the regular build dependencies and Python 3.10+
(the measured host used Python 3.14), run the following. The harness creates
and removes its own Docker network, database and application images. It does
not use the host's PGURL. A nonzero status stops the comparison and leaves
the recorded run in its directory. Inspect it before starting a new series.

```bash
cargo build --release --bin tinox
cd benchmarks/rest_latency_756
out=$(mktemp -d)
orm=alternatives/orm-list/ItemController.tnx
python3 compare_crud.py "$out/verify-orm" --verify-only --candidate "$orm"
python3 compare_crud.py "$out/verify-aggregate" --verify-only
python3 compare_crud.py "$out/wal-before" --profile before --rounds 1
python3 compare_crud.py "$out/wal-after" --profile after --rounds 1 --candidate "$orm"
python3 compare_crud.py "$out/primary" --rounds 4 --candidate "$orm"
python3 compare_crud.py "$out/sweep" --sweep --rounds 2 --candidate "$orm"
python3 compare_crud.py "$out/aggregate-profile" --profile after --rounds 1
python3 compare_crud.py "$out/aggregate-first" --rounds 2
python3 compare_crud.py "$out/aggregate-second" --rounds 2
python3 compare_crud.py "$out/aggregate-sweep" --sweep --rounds 2
python3 summarize.py results/round_trips/*
```

The last command checks the committed measurements against all raw samples.
For a new run, pass the output directories containing report.json to the
same script. Each report is summarized separately. Take medians over all
four per-build rows from the two aggregate series, including the failed
reference run. The initial `profile-before` and `profile-after` used the
profile mode before WAL timing was added. Later runs also include source
hashes, a thread failure check and extra untimed contract checks. The measured
request generator, seeds and timing convention are the same.

Both candidate builds passed the separate CRUD client from the original
comparison and the repository's verification mode. The latter checks
empty and ordered lists, missing keys, quoted and Unicode input, id handling,
stored state and 25 concurrent DELETE pairs. Each pair must yield exactly
one 204 and one 404. The external client is not required by the harness.
