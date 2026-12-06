# Changelog

All notable changes to Tinox are documented in this file.

## [Unreleased]

### Changed

- `@Blocking` routes answer with `Connection: keep-alive` like any other route: after the response the pool thread hands the connection back to the epoll worker that owns it, so keep-alive clients no longer reconnect for every request. `Connection: close` from the client, a stopping server and a worker that already left its loop still close it. In the PostgreSQL CRUD benchmark the five-client steady p50 drops from 0.385 ms to 0.31 ms; p99 and saturation throughput are unchanged (#756). Measurements: `benchmarks/rest_latency_756/`.
- PostgreSQL: a statement that a pooled connection runs a second time is prepared on that connection and executed with `PQexecPrepared`, which skips the server's parse and plan work (#756). A stale plan after a schema change is retried once unprepared; `TINOX_DB_PREPARE=0` turns the feature off (needed behind a transaction-pooling proxy such as pgbouncer). In the CRUD benchmark the five-client steady p50 drops from 0.31 ms to 0.23 ms.
- `DB::of(T)...count()` issues `SELECT count(*)` instead of selecting every column of every matching row and counting them in the program; `limit`/`offset` pages are still counted as before (#756). 20 counts over 200,000 matching rows: 0.67 s -> 0.16 s and 41 -> 10 MiB RSS.
- `@Auth("bearer"|"basic")` on a route requires an `AuthValidator` class in the program; without it compilation fails. Before, the program compiled and answered 401 to every request (#742).
- PostgreSQL: table, column and index names in a changelog are folded to lower case, as unquoted names are. A mixed-case name such as `startPrice` used to be created case-sensitive and was then not found by ORM queries (#735). Changelogs that already created mixed-case names on PostgreSQL and refer to them again need to use the lower-case name.
- `@Inject` on a field of a class without a component scope (`@ApplicationComponent`, `@Startup`, `@HttpRequestScoped`) is a compile error. It used to compile and leave the field `null` (#736). Add the scope annotation to the owning class.

## [2.9.11] - 2026-11-28

Every package is republished for compiler 2.9.11 (patch version bump).

### Fixed

- `@Amqp091Consumer` and `@Amqp10Consumer` ran their handler on a bare object, so the `@Inject` fields of a consumer that is an `@ApplicationComponent` stayed null and the first use crashed (#737). The consumer now runs on the shared singleton, as a `@WebsocketEndpoint` already did.

## [2.9.10] - 2026-11-28

**Notable change:** the Tinox garbage collector is much faster with many threads and large live heaps. Every package is republished for compiler 2.9.10 (patch version bump).

### Changed

- Small objects are allocated from thread-owned 64 KiB spans without the global heap lock (#723). Marking prefetches and, for heaps of 8 MiB and more, runs on up to four helper threads (#726; `TINOX_GC_MARKERS=N` overrides, `1` is serial). Slabs come from an `mmap` pool and the collector uses one malloc arena unless `MALLOC_ARENA_MAX` is set, which cuts peak RSS with 16 threads from about 84 MiB to 24 MiB. Measurements: `benchmarks/gc_stress/README.md`.

### Fixed

- A large allocation could be freed by a collection that started right as the pointer was returned, because the compiler kept only the block header pointer, which the mark does not recognise (#727).

### Internal

- `make test` dogfood and docs checks use the `ci` profile. New `local_gc` stress tests for parallel marking and the large-block race, and a GC stress benchmark with a Boehm comparison.

## [2.9.9] - 2026-11-26

**Notable change:** native builds now use the Tinox garbage collector by default instead of Boehm (#712). Every package is republished for compiler 2.9.9 (patch version bump; a package declaring `compiler = "2.9.8"` is rejected by 2.9.9). **Existing projects need attention only if** native C code linked through `[native]` uses Boehm's `GC_*` API directly: build it with `TINOX_GC=boehm`, or allocate through `tinox_alloc` from `runtime.h`.

### Added

- Tinox garbage collector (#712): a non-moving, conservative collector with typed slabs, ordered and scattered marking and whole-slab sweeping. It is the default for debug and release builds on Linux x86-64 **and ARM64** with glibc, and also for the REPL, `--checked` builds and `tinox docker --source-build` (which no longer forces Boehm and only installs `libgc1` when Boehm is requested). `TINOX_GC=boehm tinox build` selects Boehm; `TINOX_NO_GC` keeps its own collector-free allocator for sanitizer runs, and an explicit `TINOX_GC=tinox` there is an error. Contract and measurements: `benchmarks/local_gc/README.md`.

### Changed

- The FFI string contract now points at `tinox_alloc` (`runtime.h`) for strings returned from C; `GC_malloc_atomic`/`GC_strdup` are Boehm-only.

### Fixed

- Eager components allocated before the Tinox collector registered the main thread (#714, Bug 486).
- The REPL rejected every multi-line or `var`/`let`/`println` entry because it appended `;` to each line, which has been a parse error since newline-terminated statements (#716, Bug 487). A `;` typed by the user is now reported by the parser.
- `tinox check` skips files already covered by an earlier entry's program (#705).

### Internal

- `make test` builds the integration tests with a non-LTO `ci` profile; release builds are unchanged. The pre-push hook no longer runs `make check` for branch deletions. The `debug_info` gdb test accepts both gdb breakpoint output formats.

## [2.9.8] - 2026-11-21

**Notable change:** every package is republished for compiler 2.9.8 (patch version bump; a package declaring `compiler = "2.9.7"` is rejected by 2.9.8). **Existing projects need attention:** complexity limits are now enforced by default (see Added), so a project with very long or deeply nested functions fails to build until it is split up, annotated with `@AllowComplexity`, or set to `level = "warn"`.

### Added

- Compiler complexity analysis (#698): `[analysis]` in `tinox.toml` sets `max_cyclomatic` (15), `max_nesting` (4), `max_function_lines` (80), `max_params` (7) and `level` (`error` | `warn` | `off`; the default is `error`). A function or method over a limit fails `tinox build`/`run`/`check` with a `TINOX-COMPLEXITY` diagnostic. `@AllowComplexity("reason")` exempts one method or a whole class; `extern fn` declarations are never measured. Only the project's own sources are measured (not installed dependencies); an unknown key or an invalid value in `[analysis]` is a hard error. Reference: `docs/code-analysis.md`.

### Changed

- 37 functions across 13 stdlib packages (`amqp091`, `amqp10`, `hpack`, `http_server`, `http2_server`, `msgpack`, `oidc`, `redis`, `rest`, `websocket`, `yaml` and the core tier: `Uri`, `Cron`, `Multipart`, `Http1Stream`) were split into smaller helpers to meet the new limits. Behavior is unchanged: protocol codecs were compared against the previous sources with differential tests, and the e2e/conformance suites pass. `Cookie.validate()` is new (the validation that `toHeaderValue()` runs).

### Known issues

- `Uri.parse("http://host?query")` (a query directly after the host without a path or fragment) aborts with a `substring` range error, and `YamlParser` treats `1e` as a float and then aborts converting it. Both pre-date this release and were deliberately left unchanged by the refactoring.

## [2.9.7] - 2026-11-19

**Notable change:** every package is republished for compiler 2.9.7 (patch version bump; a package declaring `compiler = "2.9.6"` is rejected by 2.9.7).

### Fixed

- `HttpResponse.jsonObject(obj)` compiles (a generic instance method of a non-generic class was never specialized), a struct literal of a class nobody imported is a type error instead of a late codegen failure, and `@JsonSerializable` fields of type `Map<String, Int*>`, `Map<String, Bool>` and `JsonValue` serialize correctly (#640).
- `@Entity` active-record style calls (`Account.findById(id)`, `account.save()`) are reported by `tinox check` with the `DB::of(Entity)` hint (#687); `List<T>.push`/`insert` reject an incompatible element (#669); `tinox new` writes the `compiler` key once (#668); PostgreSQL changeset Boolean defaults render as `TRUE`/`FALSE` (#673); a runtime `Bool` ORM filter parameter compiles (#672); `@Config` values apply to DI-constructed components (#671); `@Scheduled` runners report readiness to a managed `@Service` (#675); `tinox install` pins the archive checksum from a warm cache (#670); an idle `@Amqp091Consumer`/`@Amqp10Consumer` no longer segfaults when a managed service is stopped with SIGTERM (#676).
- `HttpServer::listenTls` serves each connection on its own task and runs the TLS handshake there (new runtime primitive `httpServerTlsHandshake`), so idle clients no longer delay legitimate ones by 5 s each (#654).
- `@Log` classes instantiated without a struct literal (HTTP route controllers, DI singletons, WebSocket/AMQP endpoints, scheduled jobs) now get their `log` field initialised; `this.log.info(...)` in a controller no longer crashes (#674).

### Changed

- `tinox.core.logger`: `Logger` `debug`/`info`/`warn`/`error`/`setLevel`/`log` are real instance methods now. Call `log.info("msg")` instead of `Logger::info(log, "msg")`. **Breaking** for code using the static-style call.

## [2.9.6] - 2026-11-18

**Notable change:** every package is republished for compiler 2.9.6 (patch version bump; a package declaring `compiler = "2.9.4"` is rejected by 2.9.6). There is no 2.9.5 release.

### Added

- #688: MDC log fields. `Mdc::put/remove/get/clear` (`tinox.core.logger`) attach structured fields (customer number, tenant, ...) to every log record of the current request, message or task, emitted as top-level JSON keys for ELK/Kibana. They work with `TINOX_LOG_JSON=true` alone, are copied into `spawn`ed tasks, and every HTTP request and WebSocket/AMQP message starts and ends empty. Limits: 8 fields, keys 1..32 bytes `[A-Za-z0-9_.-]`, values 128 bytes, reserved log keys; rejections are counted (`tinox_mdc_rejected_total`). `@LogField` / `@LogField("key")` on a `@PathParam`/`@QueryParam` parameter logs the bound value without code. Fields never leave the process. See `docs/observability.md`.

- `application.properties` values expand environment placeholders: `key=${ENV_VAR}` (required) and `key=${ENV_VAR:default}`, several per value, with `\${` as a literal escape. The variable name is free (e.g. `app.port=${PORT:8080}`); an unset variable without default, an unterminated or empty `${}` is a startup error that names the key and variable, never a value. The key-derived override (`APP_PORT`) still wins over the file. Expanded values are not rescanned.

- #663: Material accent presets through `TINOX_UI_COLOR=red|green|blue|purple`, with matching light/dark palettes and validation.

- #660: Tinox-UI Material light and dark themes (`TINOX_UI_THEME=material` / `material-dark`), with tonal surfaces, rounded cards, readable typography, visible keyboard focus and reduced-motion support. Existing apps retain the neon default. Includes an interactive `examples/tinox_ui_material` workspace demo and explicit `Assets::shellHtmlWithTheme` selection.

### Fixed

- #661: DataGrid client tests now extract the shipped JavaScript without requiring an absent Tinox semicolon.
- #662: Notification severity styling now follows incremental updates when `kind` changes.

## [2.9.4] - 2026-11-07

**Notable change:** every package is republished for compiler 2.9.4 (patch version bump; a package declaring `compiler = "2.9.3"` is rejected by 2.9.4). The runtime now converts `Int64` minimum values correctly.

### Fixed

- #655: `Int64.toString()` returned `-8` for `INT64_MIN` (the magnitude was negated in signed arithmetic); the magnitude is now computed unsigned.
- #657 (`tinox-lsp`): completion requests on lines with multi-byte characters panicked on a non-character-boundary slice and were never answered.

## [2.9.3] - 2026-11-07

**Notable change:** every package is republished for compiler 2.9.3 (patch version bump; a package declaring `compiler = "2.9.2"` is rejected by 2.9.3). The HTTP/1 request parser in the runtime is stricter (see #648).

### Fixed

- #648: HTTP/1 request framing. Chunked request bodies are decoded (and bounded by the body limit), duplicate or malformed `Content-Length`, `Transfer-Encoding` combined with `Content-Length`, unsupported transfer codings, whitespace in header names and unknown HTTP versions are rejected with 400/413/501/505, and `HEAD` responses carry no body.
- #643 (`http2_server` 1.1.10, `hpack` 1.2.5): HTTP/2 server rewritten to pass h2spec 145/145 (frame validation, flow control, one task per connection); HPACK rejects invalid indexes and truncated input with a catchable error.
- #646 (`websocket` 1.1.7): text messages and close frames are validated (UTF-8, close codes) with close codes 1007/1002.
- #641: data race on the WebSocket debug flag found by ThreadSanitizer.

## [2.9.2] - 2026-11-06

**Notable change:** every package is republished for compiler 2.9.2 (patch version bump; a package declaring `compiler = "2.9.1"` is rejected by 2.9.2).

### Fixed

- #631: the PostgreSQL connection pool replaces a dead connection (database restart, network cut) when it is checked out. Since 2.9.1 statement failures are catchable, so a service no longer ended on a lost connection and stayed broken forever; it now recovers on the next statement.

## [2.9.1] - 2026-11-05

**Notable change:** every package is republished for compiler 2.9.1 (patch version bump; a package declaring `compiler = "2.9.0"` is rejected by 2.9.1). `tinox.core.ui` no longer loads Google Fonts by default (see #627 below). This release also makes the `websocket` and `ui` packages link against the release runtime (#620).

### Fixed

- #603: `Json::parse` decodes `\uXXXX` escapes (and `\b`, `\f`), combining surrogate pairs.
- #604: PostgreSQL `boolean` columns are read into `Bool` entity fields (they always read as false).
- #605: `Json::deserialize` throws a catchable error for JSON `null` and unparseable text instead of crashing the process.
- #610: a `return` expression is evaluated before deferred cleanup runs.
- #613: the `test_*` ignore rule no longer hides Rust test sources; `test_fixtures.rs` is tracked.
- #620: `ui`/`websocket` need runtime symbols (`wsSetContext`, ...) that 2.9.0 did not ship; 2.9.1 ships them and the packages declare `compiler = "2.9.1"`.

### Added

- **`ui` shell loads no third-party fonts by default** (#627, `tinox.core.ui` 1.1.5): the shell page no longer links Google Fonts, so it works offline and under a strict Content-Security-Policy (system fonts via `--tinox-font*`). `TINOX_UI_FONTS=google` opts back in; `system` is the explicit default; any other value is a hard startup error. **Behaviour change:** apps that relied on Inter/Space Grotesk/JetBrains Mono must set the variable.
- **WebSocket upgrade inspection** (#621): `Ws::readUpgrade(conn)`, `Ws::requestHeader(req, name)`, `Ws::acceptUpgrade(conn, req)` and `Ws::rejectUpgrade(conn, status, reason)` split `Ws::handshake` so a server can check Cookie/Origin (session auth, cross-site WebSocket hijacking) before accepting, without re-implementing the handshake. `handshake` is unchanged in behaviour. Covered by `workspace_websocket_exposes_upgrade_request_headers` (`crates/tinox/tests/local_override.rs`); needs a `websocket` package release.
- **`@Blocking(workers, queue)` routes** (#552): a REST route with a slow, blocking handler runs on its own bounded pool instead of occupying the HTTP epoll worker, so unrelated routes keep answering (about 2.8 s to 0.2 ms for a fast route behind three 1 s requests on one worker). A full queue is an immediate `503` with `Retry-After`, offloaded responses close the connection, `@Service` draining waits for queued and running requests, request-scoped injection and request ids work on the pool thread. Counters `tinox_blocking_route_jobs_total` / `_rejected_total`. `docs/blocking-routes.md`, `crates/tinox/tests/blocking_route.rs`.
- **Message translation** (#588): built-in `tr(text)`, `trc(context, text)`, `trn(singular, plural, n)` backed by gettext `.mo` catalogs (LANGUAGE/LC_ALL/LC_MESSAGES/LANG, `TINOX_LOCALE_DIR`, `TINOX_TEXTDOMAIN`, Plural-Forms expressions), `%N` placeholders filled by `.arg(String)` / `.argInt(Int64)` so translations can reorder them, string-literal texts enforced by the compiler, and `tinox i18n extract` producing a `.pot` template. Verified with `msgfmt` and `msgmerge` (`crates/tinox/tests/i18n.rs`, `docs/i18n.md`). A class's own static `tr`/`trc`/`trn` keeps winning.
- **Inherited entity columns** (#563, narrow slice): an `@Entity` may extend a non-entity, non-generic base class; the base class's fields become columns of the entity's table, in `tinox db generate`, the ORM and the object layout alike. Entity-extends-entity, generic entities/bases, redeclared inherited fields, missing bases and cycles are explicit errors instead of the former blanket rejection. Verified with `sqlite3` (`crates/tinox/tests/orm_inheritance.rs`, `docs/database-changesets.md`).
- **Faster warm feedback on densely connected projects** (#559): per-file `visibility` queries are keyed on one SHA-256 digest per parsed source instead of re-encoding every file's whole prelude closure (quadratic in connected projects); invalidation is unchanged. Warm `check` of a 150-module chain 103 to 28 ms, dense 170 to 88 ms. New `scripts/benchmark-connected.py` (chain/dense/generic topologies, popular-module body and signature edits) with raw samples in `benchmarks/connected/`.
- **Supported service stack and release manifest** (#558): `docs/supported-stack.toml` / `docs/supported-stack.md` define the pinned compiler + `http_server` + `json` + `db`/PostgreSQL + `jwt`/`oauth2`/`oidc` + `websocket` stack and the compatibility/deprecation policy; `scripts/release_manifest.py` writes `docs/releases/<compiler>.json` (compiler/runtime hashes, native builder packages, per-package archive content hashes, docs hashes, pins) and verifies the tree, strictly, and against tinox-central. `make release-manifest`, `make docs-release-check`, `tests/release_manifest_test.py`.
- **Native ARM64 coverage matrix and service lane** (#557, partial): `docs/arm64.md` inventories the architecture-sensitive surface and states what is verified; a new `arm64-services` workflow lane (databases, executor, FFI, thread roots, image execution) runs through `scripts/check-no-skips.sh`, which fails the lane when any test skips. The runtime suites also pass under `-funsigned-char` (aarch64 `char`) on x86-64. The new lane has not been run on ARM64 hardware yet.
- **Bounded executor for many small jobs** (#551): `executorCreate(workers, queue)`, `spawn f(x) on pool`, `executorShutdown(pool, drain)` and `executorStat`. Reusable workers behind a bounded queue; typed `Task<T>` results, error propagation, cancellation, scopes and telemetry/service context as for `spawn`; a full queue or shut-down executor rejects visibly; nested submit/await on the job's own executor is refused. About 12x faster than thread-per-task for 60,000 trivial jobs (`benchmarks/executor/results.md`). No library package changed: it is compiler and runtime built-ins.
- **Real-daemon acceptance of `tinox docker --source-build`** (#309, partial): `make docker-e2e` builds the builder image and a REST + SQLite image against a real Docker daemon and checks uid, read-only `/app`, readiness, persistence on the `/app/data` volume and prompt stop (`crates/tinox/tests/docker_source_build.rs`, opt-in). `tinox docker` now prints `docker run --init` (a PID 1 without a SIGTERM handler otherwise takes the full 10 s to stop), the HTTP/3 warning states that the stock builder cannot build it, and `docs/docker.md` records the measured results and the writable-path rule. PostgreSQL, MySQL and TLS images are verified against real servers too; only the two-host check remains open.
- **`DB::raw` on SQLite and MySQL** (#562, `tinox.core.db` 1.2.4, `tinox.core.outbox` 1.1.3): the parameterized raw-SQL escape hatch now works for `driver = "sqlite"` and `"mysql"` with the same contract as PostgreSQL (column-name keys, NULL columns absent, empty list for no result set, visible failures). MySQL result values are no longer cut at 511 bytes and SQL NULL is reported as NULL instead of an empty string. Verified with the `sqlite3` CLI and a real MySQL container (`crates/tinox/tests/db_raw_portable.rs`).
- **WebSocket context takeover** (#560, opt-in): `tinox.websocket.compression = context` (application.properties or `TINOX_WEBSOCKET_COMPRESSION`) keeps one DEFLATE and one INFLATE context per connection and honours the client's `*_no_context_takeover` / `server_max_window_bits` parameters. About 4x less wire data for repeated small messages at ~99 KiB per connection; the default stays stateless. Measurements: `benchmarks/websocket_compression/results.md`. `tinox.core.websocket` 1.1.3, `tinox.core.ui` 1.1.3.

## [2.9.0] - 2026-11-01

**Notable change:** `catch (e: String)` now sees typed stdlib errors as `CODE: message` (for example `IO_ERROR: ...`) instead of the bare text; catch the `@Error` class (`catch (e: IoError)`) or run `tinox migrate-exceptions`. Every package is republished for compiler 2.9.0 (patch version bump).

### API contracts, binary streaming and measurement follow-ups

- #306: additive checked filesystem outcomes retain operation/target/OS cause,
  distinguish empty reads from errors, and preserve the source on copy/move failure.
- #311: exclusive bounded TCP/TLS and Content-Length HTTP/1.1 streams, compact
  bounded gzip, byte-exact workspace HTTP/2/3 bodies and framed AMQP compact publish.
- #312: verified cgroup/container limits, repeated sustained/dependency/overload/
  recovery/OOM evidence and allocation/copy/RSS profiles; GC defaults unchanged.
- #315: transactional, broker and concurrent held-out tasks with independent
  good/bad controls, pinned service-image preflight and explicit cache policies.
  Measured model baselines still require an explicitly configured model and budget.
- #589: failed assertions now pass a valid panic message through the correct ABI.
- #591: HTTP/2 frame bytes no longer truncate at NUL; invalid peer frame maxima
  cannot stall response chunking, and a failed connection does not abort the listener.
- #592: benchmark limits are no longer inferred from wrapper metadata, and the
  load client respects Connection: close instead of reporting spurious failures.


### Added

- **Typed errors** (#524, stage 2): `throw X { message: ... }` for `@Error` classes and
  `catch (e: X)` matching the class and its subclasses (error classes may extend each other). Only the
  first matching `catch` clause runs; an unmatched error propagates after `finally`. `throw "text"` and
  `catch (e: String)` keep working. The stdlib migration is still to come, see
  `docs/checked-exceptions.md`.
- **Stdlib typed errors and `tinox migrate-exceptions`** (#524, stage 4, in progress): core modules (`Stack`/`Queue`, `Fs`, `Option`/`Result.unwrap`, `Math`, `Heap`, `Hex`, `Base64`, `Uri`, `Cron`, `Unicode`, `Regex`, `Pool`, `Mathf`, queues, `Debug`) throw `@Error` classes declared with `@Throws`; `catch (e: String)` now sees `CODE: message`. `tinox migrate-exceptions` rewrites `throw "text"` to a typed error.
- **Checked access variants** (#590): `Lists::get` (`IndexError`) and `Maps::getOrThrow` (`KeyError`) in `tinox.core.collections`; `Math::addChecked`/`subChecked`/`divChecked`/`remChecked` next to `mulChecked`, all throwing `ArithmeticError` (renamed from `MathError`).
- **`@Throws` checker** (#524, stage 3): `[language] checked_exceptions = "warn" | "error"` makes
  `tinox build`/`check` verify that every `@Error` a call or `throw` can raise is caught or declared
  (superclasses count, overrides may not add errors, lambdas inherit nothing). Interface methods may
  now carry annotations such as `@Throws`.
- **`tinox.core.unicode`** (#561): opt-in code point API (`codePoints`, `codePointCount`, `fromCodePoints`,
  `byteOffset`, `isValid`) and full default `toUpper`/`toLower` (Unicode 16.0, no locale, no final-sigma
  rule). `String` stays byte based; malformed UTF-8 throws with the first bad byte offset. Verified against
  Python for all 1,112,064 scalar values. No normalization or grapheme segmentation.
- **`[native]` in `tinox.toml`** (#485): link third-party libraries, objects and extra
  C/C++ sources (`libs`, `lib_dirs`, `rpath`, `pkg_config`, `objects`, `sources`,
  `cflags`). Sources are compiled into `.tinox/native/` with header dependency
  tracking; changed libraries and objects invalidate the application build cache.
- **`[native.test]`** (#506): overrides keys of `[native]` for `tinox test` only, so tests can
  link a test double of a native library; the rest is inherited.
- **`extern fn` C ABI specified and tested** (#486): `Bool`/`Int8`/`Int16`/`UInt8`/`UInt16`
  parameters and returns carry `zeroext`/`signext`; function types, tuples, nullable
  types, `Channel`/`Task` and `Nothing` parameters are rejected at compile time; type
  mapping and string ownership are documented in `docs/SPEC.md`.
- **Foreign threads** (#487): `tinox_thread_attach()` / `tinox_thread_detach()` in
  `runtime.h` let threads the runtime did not create use Tinox heap memory; a blocked
  main thread (GUI event loop) alongside `spawn`ed tasks is tested under GC stress.
- **`tinox.core.fs` `Watcher`** (#489): inotify-based file watching with recursive
  roots, move pairing, debounce and an overflow rescan event.
- **`InteractiveProcess`** (#490): `terminate()`, `signal(n)` and `waitReadable()`;
  pipe-mode children lead their own process group and `kill()` takes the whole tree down.
- **`tinox-lsp`** (#491-#495): find references, rename (with safety refusals),
  workspace symbols, document/range formatting, semantic tokens (full, delta, range),
  signature help, code actions (add import, organize imports), debounced diagnostics
  with related information, cleared on close, using unsaved buffers of imported files.
  See `docs/language-server.md`.
- **`--message-format=json`** for `tinox check`/`build`/`test` (#496): line-delimited JSON
  events, plus `tinox test --list` and `--format json` with per-test results and
  durations (`docs/compiler-diagnostics.md`).
- Debugger investigation (#497): `docs/debugging.md` and `scripts/debug-probe.sh`.
- **Debugging** (#498-#501): a DWARF line table per statement (breakpoints on any line,
  stepping), arguments and locals, class/`List`/`Map` types with gdb pretty-printers
  (`runtime/tinox-gdb.py`) in `--debug` builds, and `tinox dap`, a launcher for gdb's
  built-in DAP server with Tinox defaults.

### Fixed

- An `extern fn` naming a runtime symbol the compiler already declares (for example
  `tinox_clock_nanos`) no longer ends in an internal LLVM verifier error (#504): an
  identical declaration is emitted once, a different signature is a compile error that
  names both.
- `lsp_pos_to_offset` counted LSP columns in code points instead of UTF-16 units.

## [2.8.0] - 2026-10-27

### Added

- **`DB::raw(sql, params)`** in `tinox.core.db` 1.2.1 (#480): a parameterized raw-SQL
  escape hatch returning `List<Map<String, String>>` (NULL columns are absent from
  the row map). PostgreSQL only; any other driver is a compile error. Values must go
  through `params`, never be concatenated into `sql`.
- `make docs-check` parse-checks every ```` ```tinox ```` block in `docs/SPEC.md` (#470).
- Dedicated parser diagnostic for `for (x in xs)` (#470).

### Fixed

- Numeric conversions: lossy implicit conversions are rejected on all expressions,
  including call results; widening converts correctly; declared-width literal
  arithmetic; `UInt64` literals and unsigned compare/div/rem/print (#453, #473).
- Closures: assignment to a captured variable is a compile error (#460); lambda
  parameter typing (#474 diagnostics for static/instance call-shape mistakes).
- Control flow: `finally` runs on `break`, `continue` and rethrow from a catch
  (#454); exhaustive enum `match` and definite-return analysis (#426, #427);
  catch clause type must be `String` (#436); branch type checks (#428).
- Virtual dispatch for overridden class methods (#455); incompatible override
  signatures are rejected (#456).
- Strings/lists: bounds checks for `charAt`/`substring` and `List` writes (#422,
  #469); byte-string model enforced (#472); `toInt`/`toFloat` validate input
  (#466); decoders reject malformed input (#467); `List.sort` orders by content
  (#459); `s[i]` is the byte value (#458); regex classes `\d \s \w` (#468).
- `tinox fmt` is a comment- and token-preserving formatter (#465); `tinox check`
  covers every project source file (#475); unimplemented builtins are diagnostics
  (#429); `JsonValue` int-array fast path (#476).

## [2.7.0] - 2026-10-25

### Changed (breaking)

- **`[package] compiler` is required in `tinox.toml`** (#449). It must equal the
  running compiler version exactly; a mismatch or a missing field is a hard error
  (`tinox new` writes it). An installed dependency declaring a different compiler
  version is rejected too. After bumping the workspace version run
  `scripts/set_compiler_version.py`.

## [2.6.0] - 2026-10-24

### Changed (breaking)

- **Statements end at the end of the line; `;` is gone** (#445). A `;` that
  terminates a statement is a hard compile error with a migration hint, several
  statements on one line are rejected, and a statement continues on the next line
  only if the line ends with a binary operator, a comma or an open bracket, or the
  next line starts with `.`. Inside `( )` / `[ ]` newlines are whitespace. A line
  starting with `(`, `[`, `-` or `+` directly after a complete expression is a hard
  error (never silently a continuation or a new statement). Enum variants are
  written one per line. The `;` inside a C-style `for (init; cond; update)` header
  stays. All sources in this repository were migrated with the new one-shot tool
  `tinox migrate-semicolons [--check|--verify] <paths>` (also `--rust` for Tinox
  code embedded in Rust string literals and `--md` for Markdown code blocks).
  Packages published before this change contain `;` sources and do not compile
  with this compiler: they must be republished (migrate, bump, publish).
  `tinox fmt` no longer prints `;`.

### Added

- **Schema drift detection (`tinox db diff`)** (#420): compare the full changelog's
  schema with live tables, columns, types and indexes, with a non-zero exit status
  on drift. SQLite uses an in-memory replay; PostgreSQL and MySQL accept an empty
  disposable shadow database through `TINOX_DB_DIFF_URL`.

## [2.5.1] - 2026-10-23

### Added

- **`tinox --version` / `-V`** (#406).
- **Enum names, text conversion and ORM columns** (#409): a payload-free enum has
  `value.name`, `Enum::parse(text)` (fails hard on an unknown name) and
  `Enum::values()`. An `@Entity` field of such an enum type is stored as a text
  column holding the variant name; `where` filters compare by name. Enums
  declared twice under the same name (two modules) get none of this.

## [2.5.0] - 2026-10-23

### Also in this release

- **Typed tasks and structured concurrency** (#301): `spawn` yields `Task<T>`,
  `await` yields `T`, and an error thrown in a spawned function is re-thrown
  at `await`. `scope { ... }` adds child error propagation, cancellation,
  deadlines (`taskSetDeadline`) and coordinated shutdown.
- **Container-aware concurrency budgets and overload handling** (#302):
  cgroup-aware CPU detection, `TINOX_*` limits, 503 + `Retry-After` when
  overloaded, bounded queue wait, `/limits` and metrics.
- **`@Synchronized` and safe singleton publication** (#303).
- **Opt-in coordinated service lifecycle** with readiness and graceful
  shutdown (#304).
- **Structured logging, request correlation and tracing** (#305).
- **Standardized absence and recoverable-error contracts** (#306).
- **Typed REST responses** for dynamic status codes and API contracts (#307).
- **Compact byte buffers and bounded streaming** across service APIs (#311),
  with byte-exact file/stdin I/O and streaming byte primitives.
- **Explicit Linux x86-64 / ARM64 compilation targets** (#310).
- **Escape for a literal `${`** in string literals (#356).
- **`TINOX_BIND_ADDRESS`** restricts all listeners to one IPv4 address (#359).
- **Service tail-latency/memory benchmark harness** (#312), **AI coding
  efficiency evaluations** (#315) and **generated checked references and a
  compact AI guide** (#314); native microservice roadmap (#316).
- Versioned compiler diagnostics for CLI and LSP, compact JSON/text
  descriptions of resolved compiler APIs, and explained bootstrap wiring with
  validated injection graphs.
- Faster builds: cached runtime objects, reused validated builds and frontend
  queries, `make check` on cargo-nextest with dogfood in parallel, split CI jobs.

### Also fixed in this release

- Closures did not capture variables used only inside a `try` block (#357) or
  only as a ternary condition (#360).
- `Map<K,V>.set` (#351) and `List<String>.contains` (#349) generated invalid
  LLVM IR, as did pushing a bool expression into an array.
- `await a + await b` was parsed as `await (a + await b)` (#289).
- ORM: chained `first()` read the wrong field (#345); `tinox test` never opened
  the ORM connection (#350); empty results printed "row number 0 is out of
  range" on PostgreSQL (#358); inserting a never-assigned String failed
  silently (#354).
- `Fs::writeFile` and `Fs::createDirectory` failed silently (#353).
- `DataGrid` rendered rows beyond the first 10 unstyled (#361/#374).
- Recursive test discovery and collection failures; the intermittent TLS
  concurrent-close fixture (#338); GC roots are unregistered on thread exit.

### Fixed

- **`Fs::appendFile` really appends** (#352): uses the registered `fileAppendText`
  builtin (`fopen(path, "a")`) instead of reading and rewriting the whole file
  (FIFO hang, lost concurrent appends, quadratic cost).

### Added

- **Pipe-based subprocess sessions** (#355): `InteractiveProcess::startPiped`
  supports child cwd/environment, separate stdout/stderr, `closeStdin`, buffered
  `readLine` with timeout, and `exitCode`. `Process::runWithOptions` adds cwd
  and environment overrides/removals while preserving existing `run` callers
  and PTY sessions.

- Consumer-local `tinox.overrides.yaml` package overrides with transitive
  resolution, mutable-source lock records, CLI/LSP provenance and publication
  guards (#313). `make workspace-stdlib` and its separate CI lane exercise
  unpublished extended modules alongside existing registry compatibility tests.

- **`tinox docker --source-build`** (#309): compiles the project inside a
  pinned builder image (`docker/builder/Dockerfile`, tagged with the compiler
  version) in a two-stage build, so the binary is linked against the runtime
  base's glibc instead of the developer machine's. Minimal allowlisted build
  context, builder/base pinned by registry digest when resolvable, and a
  `build-info.json` + OCI labels recording compiler version, target, image
  digests and source files. See `docs/docker.md`.

### Changed

- **`tinox docker` images now run as a non-root user** (default UID 10001,
  writable `/app/data`, binary root-owned). `[docker] uid = 0` opts back into
  root explicitly; the build verifies the image's effective UID. New
  `[docker]` keys: `uid`, `builder`, `include`.
- **`const` replaces `let` for immutable bindings** (`const x = 1;`,
  `const x: Int64 = 1;`, also in `for (const i = ...; ...)` init and as
  a field modifier). `let` read like JavaScript/TypeScript's *mutable*
  block binding and caused confusion; `const` says what it means. All
  stdlib, examples, tests, and docs were migrated. `let` is still
  accepted as a legacy alias (same AST node, same immutability check)
  so already-published tinox-central packages and downstream projects
  keep compiling; `tinox fmt` and LSP hover now print `const`.

## [2.4.0] - 2026-09-21

### Breaking

- **Static calls require `::`, not `.`** (#258): `Util.twice(3)` and
  `Util::twice(3)` used to compile identically and silently, letting the
  spelling drift file to file. Now only `::` is accepted for a call whose
  receiver is statically known to be a class (`obj_is_variable` already
  decided this precisely at the call site, so the check never guesses):
  `error: static calls use `::`, not `.` -- write `Utils::add(...)``.
  `tinox.core:ui` bumped to 1.0.12 (1.0.11's `Component.initialsOf` did
  not compile under the new rule).

### Added

- **Literal field defaults** (`var x: T = <literal>;`, #256): removes the
  `initialized: Bool` + assign-everything-once boilerplate every
  `@TinoxUIApp`/`@WebsocketEndpoint`/AMQP-consumer handler grew to work
  around zeroed-but-unsafe-to-serialize fields (a zeroed `String` is a
  null pointer, safe to compare but not to serialize).
- **`@TinoxUIApp`'s ports are now optional** (#259): `@TinoxUIApp` alone
  defaults to 8080/8081 (matching what every existing example already
  hardcoded by hand); `@TinoxUIApp(9100)` derives 9100/9101. Every bound
  port across the whole program (REST/UI/WebSocket/HTTP3) is now checked
  for collisions up front, not just within one component kind — two
  auto-run servers silently sharing a port via `SO_REUSEPORT` previously
  failed only at runtime, with roughly half of all requests landing on
  the wrong process.
- **Implied imports for `@TinoxUIApp`** (#268): the `websocket`/
  `http_server` stdlib imports it needs are now implicit — their types
  were never user-written in any real annotated example. `ui` itself
  stays an explicit import (`Component` and every `@View` method
  reference it directly).
- **`Component::encodePipeList(items)`** (`tinox.core:ui`, #269): the one
  shared, validating encoder behind all 7 widget factories
  (dropdown/radioGroup/tabs/comboBox/checkboxGroup/menuBar) that used to
  inline an unvalidated `options.join("|")` — an option/label containing
  a literal `|` silently misparsed into extra items client-side.
- **`TINOX_WS_DEBUG=1`** (#270): opt-in, zero-cost-when-unset timing
  instrumentation for the WebSocket accept/handshake path
  (`httpServerAcceptConnHandle`/`httpConnReadRequest`/`httpConnSendRaw`),
  added while investigating an as-yet-unreproduced WS handshake
  read-timeout flake. Diagnostic only — the flake itself is not fixed by
  this release.
- **`tinox publish` refuses a mis-staged `tinox.core` archive** (#264): a
  new `check_stdlib_ext_layout` guard requires every `.tnx` file to live
  under `src/tinox/core/<artifactId>/` for any `group = "tinox.core"`
  package, closing the gap that let `tinox.core:ui` 1.0.9 ship as a flat,
  unresolvable, now-permanently-broken archive via plain `tinox publish`
  instead of `scripts/publish-stdlib-ext.sh`.
- **`make grammar-sync`** (wired into `make check`, #267): a plain `cmp`
  between the Eclipse and VS Code TextMate grammar copies, failing loudly
  the instant they diverge. Fixed both copies' `keyword_declaration` to
  match the lexer's real keyword set exactly (added `namespace`, `fnc`,
  `package`, `immutable`; removed the non-existent `Unit`/`pub`).

### Fixed

- **#257**: a no-argument `tinox build`/`tinox run` defaulted its entry
  to `src/main.tnx`, a filename the compiler's own `class Main`-in-
  `Main.tnx` rule forbids — broken for every project relying on the
  default (0 projects used it; 4 relied on passing the path explicitly).
  Default is now `src/Main.tnx`.
- **#261**: `[metrics] enabled = true` combined with a real `@GET`/etc.
  route failed to build (`opt: invalid redefinition of function
  'tinox_metrics_prometheus'`) — the `/metrics` shim redundantly
  re-declared two symbols already declared elsewhere in the same module.
- **#262**: a method whose only `return` lived inside a `try` block was
  rejected as "missing return statement", forcing a dead trailing
  `return` — the completeness check now descends into try/catch/finally
  bodies (`finally_returns || (body_returns && all_catches_return)`).
- **#263**: raw strings only recognized zero or exactly one `#`
  (`r"..."`/`r#"..."#`); `r##"..."##` and longer runs failed to lex.
  `read_raw_string` already handled an arbitrary hash count — only the
  dispatch condition was special-cased.
- **#265**: `docs.html`/`docs_en.html` never got a `tinox.core.db`
  module section, unlike every other published stdlib module.
- **#266**: recovered the editable example sources
  (`docs/tinox-core/{asm,db,json}/examples/`) for the 3 of 19 flagged
  modules that actually had Examples content baked into their published
  docs but no source anywhere in the repo.
- Republished `tinox.core:rest` (1.0.3) and `tinox.core:ui` (1.0.13):
  both had drifted from what's live on tinox-central since #258's
  `::`-migration touched their source without a version bump (tinox-
  central enforces immutable versions).

## [2.3.0] - 2026-09-13

### Added

- **Lambdas capture `this` implicitly** (#217): `fn() { this.x = ...; }`
  inside an instance method now compiles instead of failing with `'this'
  used outside of a method`. Captures a reference, not a snapshot —
  mutations through the captured pointer stay visible on the original
  object, identical semantics to the `let self_ = this;` alias
  workaround this replaces.
- **`Component::withDomId(id)`** (`tinox.core:ui`, bumped to 1.0.11,
  #225): renders as a literal, stable DOM `id=` attribute, unchanged on
  every render, so independently running client JS can re-locate the
  element with `document.getElementById` (a `<pre>` tailed by its own
  WebSocket, an xterm.js terminal, ...). Previously the only way to get
  one was dropping out of the typed component model into a hand-written
  `Component::html` string. Deliberately not named `withKey` —
  `TinoxUIRuntime::diff` stays strictly positional, no React-style
  identity matching implied.

### Fixed

- **#219**: indirect closure calls (a `fn`-typed local/array value, or an
  object field of `fn` type, e.g. `c.accessor(42)`) always hardcoded
  `i64` as the call's return type in codegen, breaking any caller that
  type-dispatches on the result (`println` et al.) for a
  non-`Int64`-returning closure. Fixed in both codegen paths to use the
  real inferred return type.
- **#246**: `tinox fmt --write` silently dropped backslash escapes
  inside string/char literals (`\"ERROR\"` → `"ERROR"`), corrupting
  source and breaking compilation.
- **#232**: several codegen span-construction sites (binary/unary
  operators, empty-arg-list call/method-call) computed a span covering
  only the LHS operand or a zero-width point instead of the full
  expression, breaking tooling relying on accurate spans (diagnostics,
  LSP hover/goto).
- **#229**: the one e2e fixture the dynamic-ports migration missed
  still hardcoded a literal port, flaky against port collisions.
- **#227** (closes duplicate #245): three raw-socket WebSocket e2e test
  clients predated `@TinoxUIApp`'s generated WS worker now
  unconditionally reading one initial client frame before its first
  render, so the server blocked forever waiting for it.
- **#224**: `httpConnClose()` freed a connection's TLS/SSL state
  unconditionally, racing a different thread concurrently blocked
  inside `conn_recv` on the same connection — a genuine heap
  use-after-free (confirmed via ASAN). Fixed with an atomic refcount +
  `shutdown()` pattern for both the TLS and plaintext connection
  variants. Also fixed a related SIGPIPE-on-write race surfaced during
  verification by moving SIGPIPE-ignoring into the global runtime init.
- Fixed a CI/CD flake in the Postgres transactional test suite: the
  readiness probe polled `pg_isready` from inside the container, which
  reports ready during the entrypoint's temporary-server init window
  before the real TCP listener is up. Now polls the same way the test
  itself connects (a real query, from the host, over the mapped port).

## [2.2.0] - 2026-09-11

### Breaking

- **`Component::fileUpload(uploadUrl, showProgress, onChange)`** (`tinox.core:ui`,
  bumped to 1.0.11) replaces v1's `fileUpload(onChange)`. It now really
  transfers the picked file's bytes (in 32 KB chunks, base64-encoded,
  POSTed sequentially to an app-provided companion `HttpServer` route)
  instead of only reporting the file's name, and can show a live
  percent + estimated-time-remaining readout driven by the browser's
  real `xhr.upload.onprogress` events. `uploadUrl=""` keeps v1's exact
  old behavior (no network transfer). The 32 KB chunk size isn't
  arbitrary: `tinox.core:http_server` hard-rejects any body over 4 MB,
  and measurement showed the cost of a large single request isn't
  linear anyway — a Boehm GC-triggered stop-the-world pause on the
  receive buffer's growth makes anything much larger than that a
  multi-second-to-a-minute stall per request under real concurrent
  load. `tinox.core:http_server` gained `HttpServer::options(path,
  handler)` (bumped to 1.0.4) to answer the resulting CORS preflight —
  an upload-progress listener disqualifies a request from CORS
  "simple" status regardless of headers/body size.
- **REST handler parameters now require an explicit
  `@PathParam`/`@QueryParam`/`@PostParam`/`@HttpContext` annotation.**
  The old implicit single-unannotated-`ctx`-parameter shape is a hard
  compile error, with no compatibility fallback. A handler's return
  type decides the response: `-> HttpContext` keeps manual
  response-building, anything else (a `@JsonSerializable` class,
  `List<class>`, `String`, `Int64`, `Bool`, ...) is auto-serialized as
  the JSON body.
- **Cross-namespace imports must be explicit** (issue #194, both
  phases): a name pulled in only because some *other* file in the
  program happened to import it no longer resolves — every file needs
  its own `import` for anything outside its own namespace. A file
  needs no import at all for a name in its own namespace (same
  directory), matching how the stdlib already behaved.
- **A namespace's physical folder layout must mirror its dotted path**
  (issue #185): `namespace a.b.c { ... }` must now live under a
  path ending in `a/b/c/`, hard-enforced at compile time.
- **`if` conditions must be parenthesized**, `if (cond) { ... }`,
  now hard-enforced by the parser for both statement and expression
  forms (issue #233). Scoped to `if` only — `while`/`for`/match-guard
  `if` are unaffected.

### Added

- **Tinox-UI** (`tinox.core:ui`, new extended-tier module, issue #215,
  all 8 phases): a server-driven, Vaadin/Phoenix-LiveView-style web UI
  framework — write the whole UI as a `Component` tree on the server,
  a generic client JS (baked into every compiled app, no separate
  asset to forget shipping) renders it and ships events back over a
  persistent WebSocket.
  - `@TinoxUIApp(httpPort, wsPort)` + `@View`/`@Route("/path/:param")`
    annotation sugar generates the entire HTTP shell + WebSocket
    accept loop; a hand-wired lower-level API remains available.
  - Diff-based rendering (`TinoxUIRuntime::diff`) sends only the
    changed patch ops on each event instead of the whole tree, with
    stable component ids across renders; automatic reconnect with
    exponential backoff (0.5s–10s) on a dropped connection.
  - Over 40 widgets: layout (`VBox`/`HBox`/`Spacer`), typed inputs
    (`TextField`/`NumberField`/`IntField`/`PasswordField`/
    `EmailField`/`DatePicker`/`TimePicker`/`DateTimePicker`/`Slider`/
    `ComboBox`), `Checkbox`/`CheckboxGroup`/`RadioGroup`/`Dropdown`,
    `FileUpload` (real chunked content + progress, see Breaking),
    generic `DataGrid<T>`/`GridColumn<T>` (including
    component-per-cell, sortable/hideable columns), `Tabs`/`Dialog`/
    `Accordion`/`Notification`/`ProgressBar`, `Avatar`/`Badge`/`Card`/
    `Details`/`ConfirmDialog`/`Breadcrumb`/`MenuBar`/`withTooltip`,
    `Component::jsComponent` (embed an arbitrary custom element/JS
    module) and `Component::html` (raw markup, including executable
    `<script>`), plus `Component::link`-based client-side routing.
  - A tinox-central-styled default theme (dark, glass surfaces,
    cyan/purple accents) ships for every app with no opt-in.
  - `Component::withStyle`/`withTooltip` and a client-side
    `window.tinoxSendEvent` (for a `Component::html()`-embedded
    `<script>` to trigger a real server round trip, e.g. a polling
    timer) round out the v1 escape hatches.
- **`@Getter`/`@Setter`** (Lombok-style): generates `get<Field>()`/
  `set<Field>(value)` for every field lacking a hand-written method of
  that exact name (class-level), or for a single field (field-level);
  a hand-written accessor always wins over a synthesized one.
- **`@Transactional`** (class- or method-level) wraps a method body in
  a real `BEGIN`/`COMMIT`-or-`ROLLBACK` against a new Postgres
  connection pool (`[database] pool` in `tinox.toml` now actually does
  something); propagation is `REQUIRED` (joins an already-open
  transaction on the same thread). Postgres-only for now — SQLite/MySQL
  keep their existing single-connection auto-commit behavior.
- **Real thread-safety for `Mutex`/`Semaphore`/`RWLock`**
  (`tinox.core.semaphore`): all three now wrap real POSIX primitives
  (`pthread_mutex_t`/`sem_t`/`pthread_rwlock_t`) instead of a
  non-atomic check-then-act that was never actually safe under
  contention; `lock()`/`acquire()` now genuinely block instead of
  throwing on contention.
- **`Process::run(argv, timeoutMs, stdin)`** (`tinox.core.process`):
  argv-based subprocess execution (never a shell — no injection risk)
  with captured stdout/stderr, a wall-clock timeout, and stdin
  piping. **`InteractiveProcess`**: a long-lived subprocess driven
  incrementally via `writeStdin`/`readOutput` for its whole session
  (e.g. `kubectl exec -i`), backed by a real PTY (not plain pipes), so
  interactive line-discipline (a lone `\r` for Enter) works correctly.
- **`tinox.core.kubernetes`** (new extended-tier module): a Kubernetes
  REST API client — kubeconfig/in-cluster auth including TLS
  client-cert mTLS, explicit multi-context support, a generic dynamic
  resource client covering any Group/Version/Kind (including CRDs)
  plus 19 typed accessors, typed models for the common built-in kinds,
  live `?watch=true` streaming, and Server-Side Apply.
- **`tinox graph`**: writes a Mermaid call-graph flowchart seeded from
  every auto-run entry point (REST, WebSocket, AMQP 0-9-1/1.0
  consumers, CLI `@Command`).
- **`tinox publish [--repository <id>]`/`tinox search <query>`**:
  publish the current project to a tinox-central-shaped registry
  (needs `[package] group` + `TINOX_CENTRAL_ADMIN_KEY`) and search a
  registry's package catalog, from the CLI.
- **Dev UI**: component full-state dump (real DI singleton field
  values, not just name/scope), a `/tests/run` endpoint backing a new
  Tests view (runs `tinox test` in the connected project and streams
  real PASS/FAIL output), and `/routes` now reports each route's
  param bindings plus example request/response JSON for the "Try it
  out" dialog. `tinox dev` now defaults to the published
  `ghcr.io/subnix-work/tinox-devui` image (no local Docker build
  needed first) and has a real Ctrl-C cleanup handler.
- **VS Code extension** (`editors/vscode/`): an LSP client over the
  existing `tinox-lsp` binary, same role the Eclipse plugin already
  played. **Eclipse plugin**: a real "Import Existing Tinox Project"
  wizard and distinct `src`/`tests` folder icons.
- `RouteMatcher::param()` (`tinox.core:http_server`) as a single-value
  convenience wrapper around `extractParams()`.

### Fixed

- **Runtime/concurrency**, all found under real concurrent load, not
  by inspection:
  - A fresh connection could be force-closed by the SAME event-loop
    iteration's own stale-connection scan, before ever being read once
    — an unsigned clock-read underflow from timestamping it against a
    slightly-later coarse-clock read than the iteration's own `now_ms`
    (issue #175).
  - The multi-threaded HTTP response-send loop didn't retry on
    `EINTR`, silently truncating a response whenever the GC's
    stop-the-world signal landed mid-`send()` (Bug 180).
  - An oversized request body was silently clamped and truncated
    instead of rejected — now a clean 413, both for the manually-wired
    and annotation-driven `HttpServer` paths (issue #174).
  - A WebSocket connection was force-closed after every ~5s of
    legitimate idle time (a "slow-loris" guard on `accept()` stayed
    active for the connection's entire lifetime instead of just the
    handshake) (issue #221).
  - `HttpServer::listen()` logged and silently kept running on a
    failed `bind()`, serving nothing forever with no visible error
    (issues #226, #234, #235).
  - `tinox test` silently hung instead of running, for any test file
    importing a class with its own auto-run annotations.
- **Codegen/typecheck**:
  - A subclass instance was rejected as a base-class-typed
    method-call argument or variable initializer (issue #173).
  - A closure called through an object field (not a local variable)
    always reported `i64` as its LLVM return type regardless of its
    real declared type (issue #218); the same class of bug for two
    *independently* generic-specialized closures could also collide on
    the same synthesized `__lambda_N` name (issue #222).
  - `Float64.toInt()` as a method call (not `x as Int64`) generated
    invalid LLVM IR (issue #223).
  - `ORM` `.contains()`/`.startsWith()`/`.endsWith()` silently dropped
    the entire filter (matching every row) for any non-literal
    argument — only a literal string worked before (issue #238).
  - Three Tinox-UI runtime bugs: a per-connection instance allocated
    via raw `GC_malloc` left `String` fields as an invalid null
    pointer instead of an empty string; a client-side `DIV` update
    patch wiped a `Dialog`'s whole rendered subtree instead of leaving
    structural widgets alone; an invisible placeholder component never
    got a patchable id (issues #228, #230, #231).
  - `tinox doc` silently excluded generic classes (`class Foo<T>`)
    from a module's generated docs page.
  - `return` inside a `try` (or an `@Transactional` method) skipped
    its own `finally`/commit entirely (issue #193, and the
    `@Transactional`-specific case fixed ahead of it).
- **Tooling**: `tinox-lsp` failed to resolve a project-local import
  (only ever resolved `tinox.core.*`), and separately never embedded
  `tinox.core.db` at all; the Eclipse plugin's nature/decorator
  registration silently no-op'd on a malformed `plugin.xml`, and its
  `plugin.xml` XML comments couldn't contain a bare `--` anywhere,
  which silently killed every extension registration, not just the
  malformed comment; the VS Code extension's `require`d dependency
  wasn't bundled into the packaged `.vsix`, so activation silently
  never ran.

## [2.1.0] - 2026-08-11

### Breaking

- **`class Main` is now required in every program**, including ones that
  previously relied on an auto-run annotation
  (`@GET`/`@Http3RestController`/`@WebsocketEndpoint`/`@Amqp10Consumer`/
  `@Amqp091Consumer`) alone. Each auto-run kind used to generate its own
  `@tinox_main` directly, so at most one could exist per program, they
  could never be combined, and an explicit `class Main` silently
  pre-empted all of them with no error. Every registered kind now spawns
  on its own thread from a single, unified bootstrap that also calls
  `Main.main()` — so REST + WebSocket + AMQP consumers can now coexist in
  one program, but an annotation-only file without `class Main` needs one
  added. `@Command` CLI programs and `tinox test` stay exempt.
- **The stdlib is split into a core tier (always bundled) and an
  extended tier (explicit dependency + `tinox install`)**. 41
  fundamental modules (types, collections, math, string, I/O, logging,
  concurrency primitives) stay built into the compiler and resolve
  unconditionally; 31 protocol/vertical modules (REST, AMQP 0-9-1/1.0,
  WebSocket, crypto, OAuth2/OIDC, JSON/YAML/TOML/XML/msgpack, HTTP/2/3,
  DB, …) moved to `crates/tinox-core-ext/` and must now be declared as a
  `group:artifactId:version` dependency in `tinox.toml` and
  `tinox install`ed before a program can import them — a program that
  imported one of these without declaring it now gets a hard,
  actionable error instead of silently resolving against a bundled
  copy. `tinox.toml` gains `[[repositories]]` (defaulting to
  `https://central.tinox-lang.de`), and installed coordinate
  dependencies land in a new global, Maven-style cache
  (`~/.tinox/repository/`, `TINOX_HOME`-overridable) shared across every
  project on the machine.

### Added

- **`tinox docker`**: compiles the project and packages the binary into
  a minimal Docker image. A new `[docker]` section in `tinox.toml`
  declares the ports to `EXPOSE`, plus optional `image`/`base`/
  `extra_packages` overrides (default base `debian:trixie-slim`). Only
  installs the runtime shared libraries actually linked, and runs `ldd`
  inside the freshly built image afterward — hard-fails with the exact
  missing library instead of silently shipping a broken image.
- **Startup banner**: every compiled program with at least one auto-run
  endpoint now prints an ASCII banner, the `tinox.core` modules declared
  in `tinox.toml`, each endpoint's protocol + port, and the bootstrap's
  own elapsed time — on by default, no `import tinox.core.logger;` or
  annotation needed. Opt out per project with `[startup]`/
  `banner = false` in `tinox.toml`.
- **Five new stdlib modules**: `tinox.core.compress` (gzip/raw-DEFLATE,
  [#132](https://github.com/subnix-work/tinox/issues/132)),
  `tinox.core.sse` (Server-Sent Events,
  [#133](https://github.com/subnix-work/tinox/issues/133)),
  `tinox.core.smtp` (SMTP client incl. STARTTLS/AUTH PLAIN,
  [#134](https://github.com/subnix-work/tinox/issues/134)),
  `tinox.core.redis` (RESP2 client,
  [#135](https://github.com/subnix-work/tinox/issues/135)), and
  `tinox.core.msgpack` (MessagePack codec,
  [#136](https://github.com/subnix-work/tinox/issues/136)).
- **Transitive dependency resolution** for `tinox install`/`add`: a
  dependency's own declared dependencies are now discovered and
  installed too, not just the direct list
  ([#157](https://github.com/subnix-work/tinox/issues/157)). An import
  resolving against two different installed dependencies at once is now
  a hard, actionable error instead of a silent first-match
  ([#156](https://github.com/subnix-work/tinox/issues/156)).
  `tinox package` now archives `tinox.toml` itself, so a published
  package's own dependencies are discoverable by its consumers.
- **`tinox doc`**: generated pages gain Description (from `tinox.toml`),
  Dependencies (linked to sibling doc pages), and Examples sections
  ahead of the existing auto-extracted API reference; published doc
  pages now exist for all 72 tinox-core modules.
- **`docs.html`/`docs_en.html`** redesigned to match tinox-central's
  dark, glassy theme and use the full page width; every per-module
  stdlib reference section now embeds the corresponding
  `docs/tinox-core/<module>/<version>/docs.html` page via `<iframe>`
  instead of duplicating its content by hand.
- **Fuzzing**: a dedicated HTTP/2 frame-parsing target
  ([#111](https://github.com/subnix-work/tinox/issues/111) follow-up),
  a `make fuzz` target running all seven harnesses against their seed
  corpus, and weekly CI wiring.

### Fixed

- **Generics/typecheck/codegen**: own-type-param generic instance
  methods (e.g. `Option<T>.map<U>`) had no instance-call dispatch path
  and ICE'd ([#153](https://github.com/subnix-work/tinox/issues/153)),
  including when chained with no intermediate `let`
  ([#158](https://github.com/subnix-work/tinox/issues/158)).
  `Class<T>::method(...)` (type args before `::`) discarded them
  entirely, ICE'ing on codegen
  ([#166](https://github.com/subnix-work/tinox/issues/166)). An
  arrow-sugar lambda (`n => ...`) passed to a generic instance method
  silently mis-specialized its type param to `Int64`
  ([#165](https://github.com/subnix-work/tinox/issues/165)). Namespace-
  wrapped generic classes (essentially all of the stdlib) were missing
  call-site type-argument unification entirely, breaking any bare-
  chained factory call with no `let`
  ([#161](https://github.com/subnix-work/tinox/issues/161)). Interface
  vtable dispatch hardcoded `i64` as every method's return type
  regardless of its real declared type, corrupting `String`/`Bool`-
  returning interface calls. The same symbol declared via `extern fn` in
  more than one file merged into one program produced a duplicate LLVM
  `declare` ([#168](https://github.com/subnix-work/tinox/issues/168)).
- **`List<Int64>.join()`** segfaulted immediately — no element-type
  check, reinterpreted raw integers as string pointers; now a
  compile-time error
  ([#164](https://github.com/subnix-work/tinox/issues/164)).
- **`@inline`** ICE'd on any function/method with a non-void return
  type — `alwaysinline` was emitted in the LLVM IR return-value-
  attribute position instead of the function-attribute position.
- **O(n²) string building** (`s = s + fromCharCode(...)` in a loop) was
  quadratic across several stdlib modules (WebSocket, HPACK, AMQP
  0-9-1/1.0, HTTP/2, Redis, Base64/Hex, JWT, URI, Crypto) — replaced
  with a single-pass byte-collect-then-convert
  ([#167](https://github.com/subnix-work/tinox/issues/167)).
- **HTTP route params**: `route_matches()` reused a single stack buffer
  across `:param` names, so every parameter but a route's last one
  silently resolved to `""`
  ([#176](https://github.com/subnix-work/tinox/issues/176)).
- **Package manager**: dependencies were read from a separate
  `tinox.yaml` that no other subcommand consulted, so `tinox add`/
  `install` never actually took effect — moved into `tinox.toml` itself
  ([#154](https://github.com/subnix-work/tinox/issues/154)). `tinox
  new`'s scaffold failed both `tinox run` and `tinox test` out of the
  box ([#155](https://github.com/subnix-work/tinox/issues/155)/
  [#159](https://github.com/subnix-work/tinox/issues/159)).
  `tinox install` now understands tinox-central's base64-JSON artifact
  envelope and exits non-zero on partial failure.
- **`docs.html`/`docs_en.html`/`README.md`**: every code example still
  used the pre-2.0.0 bare top-level `fn main()` shape and failed to
  compile as written; all ~70 examples fixed and individually
  re-verified against the real compiler
  ([#160](https://github.com/subnix-work/tinox/issues/160)/
  [#163](https://github.com/subnix-work/tinox/issues/163)).
- **`tinox docker`**'s default base image bumped from
  `debian:bookworm-slim` to `debian:trixie-slim` — the older default's
  glibc (2.36) proved too old for a host-compiled binary from any
  reasonably current dev machine, tripping the post-build `ldd` check
  on the very first real-world use rather than being a theoretical edge
  case.

### Changed

- `tinox.core.metrics.Stopwatch` renamed to `MetricsStopwatch` to avoid
  a bare-name collision with `tinox.core.time.Stopwatch`
  ([#170](https://github.com/subnix-work/tinox/issues/170) — the
  underlying lack of module-qualified symbol keys in tinox-typecheck is
  a larger, cross-cutting gap left open for a future pass).

## [2.0.0] - 2026-08-02

### Breaking

- **Mandatory class-qualified function calls** ([#149](https://github.com/subnix-work/tinox/issues/149)).
  A top-level `fn`/`fnc` declaration with a body is now a hard compile
  error (`extern fn` FFI declarations stay legal). Every program needs an
  entry point shaped exactly `class Main { fnc main() -> Int32 }`, living
  in a file named `Main.tnx` (per the existing one-class-per-file rule).
  A same-class bare call (`helper()` from another method of the same
  class) is resolved automatically; a call into a *different* class still
  needs the `ClassName::method()` form. Existing programs using top-level
  `fn` need migrating — wrap the entry point and any free helper
  functions in a class.

### Fixed

- **Memory safety**: `tinox_HttpServer_listen`'s epoll worker threads
  could crash inside GC-managed memory under allocation-heavy
  annotation-driven (`@GET`/`@POST`/…) routes
  ([#140](https://github.com/subnix-work/tinox/issues/140)). Root cause:
  several `static __thread` runtime buffers hold pointers to GC-managed
  memory, but Boehm GC does not automatically scan thread-local storage
  as roots — now explicitly registered via `GC_add_roots()` on every
  thread that can run Tinox code.
- `Map<K, V>` with a non-`String` key (`Int64`, `Bool`, …) segfaulted
  immediately on `insert`/`get`/`contains`/`remove` and on `m[key]`
  indexing — the key's raw bit pattern was reinterpreted as a pointer
  instead of being stringified
  ([#129](https://github.com/subnix-work/tinox/issues/129)).
- A struct literal omitting a declared field (or naming an unknown one)
  silently left the field as uninitialized garbage instead of failing to
  compile
  ([#130](https://github.com/subnix-work/tinox/issues/130)).
- Two classes sharing a bare name across different imported modules
  silently corrupted each other's codegen field layout, surfacing as a
  confusing "field not in layout of typed class" internal error; now a
  clear compile-time diagnostic
  ([#139](https://github.com/subnix-work/tinox/issues/139)).
- An `Int32`-returning call result used in a binary expression and
  stored into an `Int32` local generated invalid LLVM IR (an `i64`/`i32`
  type mismatch)
  ([#150](https://github.com/subnix-work/tinox/issues/150)).
- `resolve_entry_file` ignored `tinox.toml`'s `[package] entry` field,
  always falling back to the hardcoded `src/main.tnx`
  ([#152](https://github.com/subnix-work/tinox/issues/152)).
- `fuzz/{hpack,amqp091,amqp10}/build.sh` failed to link, missing `-lz`
  ([#151](https://github.com/subnix-work/tinox/issues/151)).
- Verified the `@Auth` annotation's credential-validation fix (default-
  deny without a registered `AuthValidator`) actually holds
  ([#141](https://github.com/subnix-work/tinox/issues/141)).

## [1.0.2] - 2026-07-28

Security and robustness hardening. 23 issues found by an automated
security review and independently verified against current source
before fixing — see [#86](https://github.com/subnix-work/tinox/issues/86)
through [#108](https://github.com/subnix-work/tinox/issues/108) for full
root-cause/fix/verification details on each. No breaking changes.

### Fixed

- **AMQP 1.0 / 0-9-1**: `Amqp10Reader`/`AmqpReader091` had no bounds
  checking, so a malformed or truncated broker frame (including a
  heartbeat reused as a SASL frame) crashed the client
  ([#86](https://github.com/subnix-work/tinox/issues/86),
  [#89](https://github.com/subnix-work/tinox/issues/89)). SCRAM-SHA-256's
  broker-supplied iteration count had no upper bound, enabling a CPU-DoS
  during connect
  ([#87](https://github.com/subnix-work/tinox/issues/87)).
  `Amqp10Connection::connect()` had no TLS variant, so SASL
  credentials went out in cleartext — added `connectTls()`
  ([#88](https://github.com/subnix-work/tinox/issues/88)). Failed dials
  leaked the socket fd
  ([#90](https://github.com/subnix-work/tinox/issues/90)).
- **WebSocket / HTTP / HTTP/2**: TLS accept had no receive timeout, so
  one stalled client could hang the whole HTTPS/WSS server
  ([#91](https://github.com/subnix-work/tinox/issues/91)). WebSocket
  control frames (Ping/Pong/Close) didn't enforce RFC 6455's
  FIN/length limits
  ([#92](https://github.com/subnix-work/tinox/issues/92)). An HTTP/2
  stream's header block/body could grow without bound across
  CONTINUATION/DATA frames
  ([#94](https://github.com/subnix-work/tinox/issues/94)). The response
  header buffer could overflow on the stack
  ([#95](https://github.com/subnix-work/tinox/issues/95)), and
  Content-Length had no cap
  ([#96](https://github.com/subnix-work/tinox/issues/96)).
- **Runtime memory safety**: an integer overflow in the array allocator
  could corrupt the heap for large peer-controlled lengths
  ([#93](https://github.com/subnix-work/tinox/issues/93)). The JSON
  parser could loop forever on malformed input
  ([#97](https://github.com/subnix-work/tinox/issues/97)). The ZIP
  reader trusted an entry's uncompressed size independent of its
  compressed size, allowing an out-of-bounds read from a crafted archive
  ([#98](https://github.com/subnix-work/tinox/issues/98)). The
  Prometheus metrics formatter could overflow its output buffer with
  long metric names
  ([#99](https://github.com/subnix-work/tinox/issues/99)).
- **Package manager**: `tinox install` used a dependency's
  group/artifactId/version directly as filesystem path components,
  allowing a malicious `tinox.yaml` to write files outside
  `.tinox/deps` (critical)
  ([#100](https://github.com/subnix-work/tinox/issues/100)).
- **Concurrency**: the cross-function exception slot
  (`@__tinox_err`) was a process-wide global instead of thread-local,
  so concurrent HTTP request handlers could race on each other's
  thrown/caught values — now `thread_local`
  ([#101](https://github.com/subnix-work/tinox/issues/101)). The
  SQLite statement cache and the Postgres connection had no locking
  despite the HTTP server running handlers concurrently
  ([#102](https://github.com/subnix-work/tinox/issues/102),
  [#103](https://github.com/subnix-work/tinox/issues/103)).
- **Auth / REST framework**: `@Auth("bearer"/"basic")` only checked
  the Authorization header's scheme prefix and never validated the
  actual credential — it now fails closed by default and requires the
  application to register a real validator via the new
  `RestApi::setAuthValidator()`
  ([#104](https://github.com/subnix-work/tinox/issues/104)).
  `Jwt::verify()`/`decode()` ignored `exp`/`nbf` claims, accepting
  expired tokens
  ([#105](https://github.com/subnix-work/tinox/issues/105)).
  `Http::setHeader()` had no CRLF validation, allowing header
  injection from `RestClient`/`RequestBuilder`
  ([#106](https://github.com/subnix-work/tinox/issues/106)). Generated
  `toString()`/`toJson()` keyed the `@Sensitive`/`@Masked`/
  `@DoNotSerialize` skip-set by the wrong class, so an inherited
  sensitive field leaked in a subclass's output
  ([#107](https://github.com/subnix-work/tinox/issues/107)).
- **CI**: the `jgrep-tinox` dogfood checkout was unpinned and the
  workflow had no explicit least-privilege `permissions:` — now pinned
  to a commit SHA with `contents: read`
  ([#108](https://github.com/subnix-work/tinox/issues/108)).

### Added

- `Amqp10Connection::connectTls(host, port, user, pass, verify)` — TLS
  variant of `connect()`.
- `RestApi::setAuthValidator(fnc(String, String) -> Bool)` — registers
  the credential validator used by `@Auth`-protected routes.

## [1.0.1] - 2026-07-27

Packaging fix, no language/stdlib changes.

### Fixed

- The `tinox` binary was not relocatable: `tinox build`/`tinox run`
  located `runtime.c` via an absolute path baked in at Rust compile time
  (`CARGO_MANIFEST_DIR`), with no fallback or override. On any machine
  other than the one it was built on, every build failed
  ("Runtime compilation failed"). Standard library imports
  (`import tinox.core.*` — used by nearly every non-trivial program) had
  a partial fix already (`TINOX_PATH` env var) but no system-install
  fallback either, failing with `"TINOX_PATH not set and dev path not
  found"`.

  Both now additionally fall back to a fixed system path
  (`/usr/share/tinox/runtime.c` and `/usr/share/tinox/core`) after the
  existing `TINOX_PATH`/dev-checkout checks, so a distro-packaged
  `tinox` binary (e.g. the AUR `tinox-bin` package, which installs to
  those paths) works standalone. See
  [#85](https://github.com/subnix-work/tinox/issues/85).

## [1.0.0] - 2026-07-27

First official release. Tinox is a native, statically typed programming
language with an LLVM backend, garbage collection, and concurrency
support.

### Language

- Lexer with Unicode support, string interpolation, and ranges (`..` / `...`).
- Full recursive-descent parser producing a complete AST.
- Static type checker: base types, classes, interfaces, enums, generics
  (monomorphized), function types, annotations.
- LLVM IR code generator, including `@inline` support and a typed
  value bridge between typecheck and codegen.
- C runtime (pthread-based): `spawn` starts a real POSIX thread, not a
  cooperative coroutine.
- Classes with inheritance, interfaces with vtable dispatch, enums with
  pattern matching, generics, tuples, arrays, lambdas/closures, `Map`,
  `defer`, `try`/`catch`/`finally`/`throw`, an import system, and an
  annotation system (`@Name`/`@Name(args)`) validated by the compiler.
- Async/concurrency: `spawn`/`await`, channels, `select`.
- **Hard compiler rule (new in this release):** a `.tnx` file may contain
  at most one top-level `class`/`interface`/`enum`; if it has one, the
  filename must match the type name exactly. Multi-type modules are
  directories with one file per type.

### CLI

`tinox build` / `run` / `check` / `fmt` / `fmt --write`. `--checked` build
mode enables a heap-kind registry that guards array/map runtime functions
against dispatch-on-wrong-type bugs.

### Standard Library (`tinox-core`, 50+ modules)

- **HTTP:** `http_server` (incl. `listenTls` for HTTPS), `rest_framework`
  (annotation-driven REST controllers: `@GET`/`@POST`/`@PUT`/`@PATCH`/
  `@DELETE`, `@Path`, `@Produces`, `@Consumes`, `@StatusCode`, `@Auth`),
  `mini_http`.
- **WebSocket (v1):** RFC 6455 server (`websocket`), `wss://` (TLS), and
  an annotation-driven form (`@WebsocketEndpoint`/`@OnOpen`/`@OnMessage`/
  `@OnClose`). Known v1 gaps: no fragmentation, no client, no
  permessage-deflate.
- **AMQP-0-9-1 client (v1):** `amqp091` for brokers such as RabbitMQ,
  including `amqps://` (TLS). Known v1 gaps: no multi-channel, no
  `exchange.declare` (default/broker-predefined exchanges only), no
  publisher confirms, no annotation-driven consumer API, no
  heartbeat/auto-reconnect.
- **AMQP-1.0 client:** `amqp10`, a separate implementation (own type
  system, Connection→Session→Link hierarchy with credit-based flow
  control). Covers multiple sessions/links per connection, SASL PLAIN
  and SCRAM-SHA-256, delivery states beyond `accepted` (`rejected`/
  `released`/`modified`), transactions, link recovery/resumption,
  heartbeat/auto-reconnect, and an annotation-driven consumer API
  (`@Amqp10Consumer`/`@OnMessage`).
- **Data:** `json`, `csv`, `xml`, `yaml`, `toml`, `regex`, `base64`, `hex`.
- **Security:** `crypto` (incl. AES, PBKDF2/HMAC-SHA-256), `jwt`.
- **Persistence:** SQLite-backed ORM (`db`, `@Entity`), CRUD example app.
- **Collections/utilities:** `collections`, `queue`, `stack`, `heap`,
  `trie`, `graph`, `bitmap`, `set`, `cache`/`LruCache`, `math`/`mathf`/
  `mathx`, `string`, `time`/`duration`, `uuid`, `random`, `decimal`,
  `complex`.
- **System/async:** `fs`, `io`, `env`, `process`, `socket`, `cron`,
  `events` (EventEmitter), `pool`, `semaphore` (Mutex/RWLock),
  `ratelimit`, `metrics`.
- **Protocol/format internals:** `hpack` (HTTP/2 header compression),
  `http2_server`.

### Tooling

- Language Server Protocol implementation (`tinox-lsp`).
- Eclipse plugin.
- `tinox fmt` formatter.
- REPL: not yet implemented (planned).

### Testing & CI

- Golden end-to-end tests (`tests/e2e/*.tnx`), a generated context
  matrix, a boundary-value suite, and a stdlib smoke gate exercising
  every `tinox-core` module.
- `make check` (clippy with zero warnings, unit tests, e2e/matrix/
  boundary/stdlib_smoke, and a dogfood pass building examples/
  benchmarks and a downstream project) gates every commit via a
  pre-push hook and GitHub Actions.
- `make asan` (AddressSanitizer, plain malloc) and `make checked`
  (heap-kind registry) as periodic/pre-release deep-verification passes,
  outside the default `make check` gate.

### Known limitations in this release

- [#84](https://github.com/subnix-work/tinox/issues/84): `DB.of(EntityClass).save(...)`
  / `.delete(...)` are not recognized as ORM query-chain terminals and
  currently fail to compile (invalid LLVM IR) rather than silently
  misbehaving. Affects `examples/crud` only; not exercised by any
  `tests/e2e/orm_sqlite_*.tnx` test, which use `filter`/`count`/`first`/
  `list` instead.
- See the README sections on the WebSocket and AMQP-0-9-1 clients above
  for their documented v1 scope limitations.

### Project history

This release consolidates over 250 commits and 80+ tracked issues
(bug fixes and feature work) since the initial compiler bring-up. Full
history: [GitHub issues](https://github.com/subnix-work/tinox/issues?q=is%3Aissue).
