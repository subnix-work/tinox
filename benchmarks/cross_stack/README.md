# Tinox and Go under an equivalent HTTP contract

[Issue #707](https://github.com/subnix-work/tinox/issues/707) compares two small Linux services. See [measurements and limitations](RESULTS.md) and [all measured phases](results/metrics.csv). The experiment measures this HTTP client, Docker bridge, application, database and host together. It cannot rank languages or isolate code generation.

## Reproduce

Use the repository revision containing these fixtures on Linux x86-64. The reference host has Docker Engine with cgroup v2, readable host /proc and /sys/fs/cgroup, a local Docker socket, logical CPUs 2 through 9 available, glibc, taskset, ldd and the Tinox build prerequisites including LLVM and libpq. Use Go 1.27.5, Rust 1.100.1 (`rustc`, `cargo`), Python 3.14.10 and Tinox 2.9.11. The recorded compiler source is d7c4d82b. The benchmark change only adds fixtures and a test target invocation. The runner checks the Go and Rust versions, builds Rust with `cargo build --release --locked` against the committed `rust/Cargo.lock`, and compares Tinox's resolved lock to dependencies.lock. Go uses go.mod and go.sum with module edits disabled. The PostgreSQL 17.5 Alpine image is pinned by digest in run.py. The Docker host must allow image builds and loopback port publishing.

From the repository root run

```sh
cargo build --release --bin tinox
cd benchmarks/cross_stack
(cd go && go test ./... && go vet ./...)
(cd rust && cargo build --release --locked)
python3 -m unittest report_test
python3 run.py --check-only
python3 run.py --out local-run
python3 report.py local-run --write
python3 report.py local-run
python3 run.py --peak --out local-peak
python3 report.py local-peak --write
```

Choose a fresh output directory for each run. Allow about eight minutes for the full series. The optional contract-only command does no timing. The main command always checks both services first. It creates private scratch images, a Docker network, a PostgreSQL container and disposable app containers, and removes them on normal exit. The database has no published host port. Only the application is published on an OS-selected loopback port. Use a dedicated test host. The benchmark consumes substantial CPU and creates database and network load.

To audit the committed figures without Docker, run `python3 report.py results`, `python3 report.py peak` and `python3 report.py pilot`. The reader verifies both contract gates, the expected phase matrix, one sample per scheduled request and the stored CSV. It rejects the deliberately incomplete interrupted directory. `make service-benchmark-test` includes the Python accounting regressions. Go and Docker remain standalone prerequisites for the live experiment.

## External contract

The measured domain consists of HTTP/1.1 requests with keep-alive, positive decimal IDs in range and JSON objects with one signed integer field named `value`. Equality means identical status and decoded JSON. Whitespace has no significance. No authentication, TLS, compression, pipelining or request retries are configured by the harness. Go's transport can transparently retry eligible requests on a reused connection. Malformed JSON, additional fields, non-integer types, invalid paths and database outages have no equivalence claim.

| Request | Successful response | Expected failure |
| --- | --- | --- |
| POST /validate with a JSON body | 200 and the original value between 1 and 1000 inclusive | 422 and an empty object outside that range |
| POST /items/{id} | 201 and value 1 for a new key | 409 and an empty object on duplicate |
| GET /items/{id} | 200 and the current value | 404 and an empty object on absence |
| PUT /items/{id} | 200 and the value after incrementing by one | 404 and an empty object on absence |
| DELETE /items/{id} | 200 and the removed value | 404 and an empty object on absence |

Both implementations use the same parameterized SQL against `items(id bigint PRIMARY KEY, value bigint NOT NULL)`. Each database request executes one statement in its own explicit transaction under PostgreSQL's default isolation. Missing rows and duplicate insertions commit without changing state. Tinox uses an injected store with `@Transactional` and eight blocking workers. Go uses net/http and pgx transactions. Both pools have a limit of eight connections. These tests establish committed state for the specified requests. They do not measure isolation anomalies or rollback under injected faults.

Before either implementation is timed, a separate Python client checks boundary values −1, 0, 1, 1000 and 1001, missing rows, creation, duplicates, retrieval, update and deletion. It checks status, JSON media type and content, requires persistent responses and compares the entire sorted table through psql after each database request. During load the client validates status and the expected numeric value on every received response.

## Rust fixture (#823) and how it differs

`rust/` implements the same contract with axum 0.8.9 (hyper 1.13.1, HTTP/1.1 only), tokio 1.54.2, serde_json 1.0.157 and tokio-postgres 0.7.19 behind a deadpool-postgres 0.14.2 pool of eight connections. Dependency versions are pinned by `rust/Cargo.lock`. The same black-box client and psql state comparison gate it (`python3 run.py --check-only` prints `rust contract passed`) before any timing. `--stacks tinox,go,rust` selects a subset for a run. Older result directories without a `stacks` field are read as Tinox and Go only.

Differences that matter before comparing numbers:

| Aspect | Tinox | Go | Rust |
| --- | --- | --- | --- |
| HTTP server | epoll workers from the runtime | net/http, goroutine per connection | hyper on a tokio multi-thread runtime |
| Threads seen | runtime limits from cgroup/affinity | GOMAXPROCS from the cpuset (2) | tokio workers = available parallelism (2) |
| DB access | eight blocking workers, `@Transactional` | pgx transactions, async | tokio-postgres transactions, async, `prepare_cached` per connection |
| Statement caching | driver default | pgx default (statement cache) | explicit per-connection prepared statement cache |
| Build | `tinox build --release` | static, `-s -w`, CGO off | `--release`, fat LTO, one codegen unit, `panic = "abort"`, stripped |
| Linking in the image | dynamic glibc, libraries and loader copied | static | dynamic glibc, libraries and loader copied like Tinox |
| `/validate` body | ignores unknown fields | ignores unknown fields | ignores unknown fields; non-integer `value` is 422 like Go |
| Response bytes | `{"value":n}` | `{"value":n}\n` | `{"value":n}` (equal as decoded JSON) |

All three run one statement per explicit transaction, a missing row commits and answers 404/409, and any database error answers 500. None of them retries.

## Resource budget and schedule

- Tinox uses `tinox build --release` with TINOX_PORT=8080 and the pinned db, json and http_server modules. Go uses `CGO_ENABLED=0 go build -mod=readonly -buildvcs=false -trimpath -ldflags="-s -w"`. Scratch images run as UID 10001. Tinox ships its loader and the shared libraries resolved by ldd. Go ships a static executable. See environment.json for the host, dependency hashes, generator digest and Docker image sizes. Host library versions can affect a rebuild.
- The app gets CPUs 2–3, a two-CPU quota and 256 MiB. PostgreSQL gets CPUs 4–5, a two-CPU quota, 512 MiB, synchronous_commit and fsync enabled. Each memory-plus-swap limit equals its memory limit. The Go load client runs on CPUs 6–9 with GOMAXPROCS=4. Affinity does not reserve those CPUs from other processes.
- Each stack runs twice per workload. The order reverses in the second repetition. An app starts fresh for each workload and repetition. Readiness is wall time from docker run through port lookup and a successful JSON validation, including container startup. PostgreSQL stays up. The first second measures application startup after readiness. A 20-second fixed-rate phase precedes the three-second sweep points. The separate peak experiment starts fresh services and follows a one-second warm-up with two seconds at 400,000 JSON requests/s. The database resets to 1,024 keys of value 1 before each database phase. Connections are fresh for each load process. The application and database caches can remain warm.
- Sixteen independent workers schedule requests at fixed offsets from a common start. Each worker permits one outstanding request on a persistent connection. JSON always validates 73. CRUD creates, reads, increments and deletes a unique key per cycle. The mixed workload does four reads and one increment per key. Each worker owns 64 of the seeded keys, visiting them in order. Workers have disjoint IDs. Lost operations can change later expected values, so some observed errors are consequences of earlier ones.
- Queueing counts from the planned send instant. A request over 250 ms late expires before dispatch. Each dispatched operation has a separate 250 ms network timeout. This avoids repeatedly cancelling otherwise healthy connections as the queue builds. Late responses include all queue time. Throughput divides correct responses by the longer of scheduled duration and elapsed time through worker completion. The generator itself can saturate. Its scheduler, transport and Docker port forwarding contribute to the observed tails.

## Raw data and decision rule

Each runs.jsonl record points to a gzip CSV in schedule order without a header. Column one holds elapsed microseconds from intended send to completion or abandonment. Column two holds 0 for success, a positive unexpected HTTP status, −1 for queue expiry, −2 for timeout, −3 for transport failure or −4 for incorrect content. Every unsuccessful slot contributes once to the error rate. Timeout rate is the −2 fraction of all slots. Latency uses nearest ranks on successes only. A percentile is omitted unless its upper tail has at least ten expected samples, so p99 needs 1,000 successes and p99.9 needs 10,000.

A sweep point qualifies if **both** repetitions have p99 at most 20 ms and at most 0.1% unsuccessful slots. The report selects the highest qualifying offered rate, gives the arithmetic mean of the two achieved throughputs and reports the worse p99. It does not interpolate between rates. An empty qualification means insufficient observations or a missed budget. The maximum offered rate is a test input.

CPU time is the change in the app cgroup's usage_usec around the entire client process. RSS and cgroup memory are maxima of host VmRSS and memory.current samples taken about every 50 ms. Short peaks may be missed. These metrics exclude the database and client. Image bytes come from Docker image inspect, before registry compression. Executable size excludes shared libraries. Each process's ready_ms repeats across its phases.
