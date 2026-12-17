# Sanitizer and checked-runtime qualification

A release candidate gets three instrumented lanes: AddressSanitizer, ThreadSanitizer
and the checked runtime. Each lane run is attributable to a commit and fails visibly.
The lanes are defined in `scripts/sanitizer_lanes.json`. `scripts/qualify_sanitizers.py`
runs them (#816).

```sh
make asan       # or: make tsan, make checked
python3 -m json.tool "$(ls -td target/qualification/asan-* | head -1)/qualification.json"
```

## What a lane records

`target/qualification/<lane>-<timestamp>-<pid>/qualification.json` holds:

- the commit and whether the tree was dirty;
- the versions of clang, llc, rustc, cargo and python;
- `TINOX_CFLAGS` and the sanitizer options;
- the collector;
- every mandatory suite, with the area it covers and its executed test count;
- skipped, ignored and failed tests (from `scripts/check_coverage.py`, required policy);
- one entry per sanitizer report file: its SHA-256, the sanitizer kind, and the issue that explains it, if any;
- the unsupported combinations;
- the duration, the errors and the result.

The same directory keeps `output.log`, the check_coverage JSON and `reports/` with the raw
sanitizer reports.

A lane fails when:

- a test fails;
- a mandatory suite executed no test, or skipped or ignored any;
- the sanitizer wrote a report that `known_findings` does not explain.

Report files count, not only exit codes. A test only notices a race or an overflow if it happens to check the program's exit code.

## Lanes

| Lane | `TINOX_CFLAGS` | Collector | Areas |
|---|---|---|---|
| asan | `-fsanitize=address -g -DTINOX_NO_GC` | none (calloc, nothing freed) | e2e, boundary, ABI (`extern_ffi`), task, service, shutdown |
| tsan | `-fsanitize=thread -g -DTINOX_NO_GC` | none (malloc) | ABI, task, service, shutdown |
| checked | `-DTINOX_CHECKED` | tinox (compiler default) | e2e, boundary, ABI (`extern_ffi`, `foreign_threads`), collection (`local_gc`), task, service, shutdown |

## Instrumentation differences

- **No collector under ASan and TSan.** Both sanitizer lanes build `runtime.c` with
  `-DTINOX_NO_GC`. ASan cannot see Boehm's heap, and Boehm's stop-the-world signals break TSan.
  Nothing is freed, so use-after-free of collected memory cannot occur and leak detection is
  off (`detect_leaks=0`). Collection behaviour is qualified only in the checked lane.
- **TSan sees only the runtime.** The LLVM code the compiler emits is not instrumented. TSan
  finds races inside `runtime.c` (task registry, workers, limits, metrics, service
  coordination), not in user code. Thread-leak reports are off, because many tests
  deliberately leave a service task running at exit.
- **The checked runtime** makes the array and map runtime functions verify the heap kind of
  their pointer, so a dispatch bug aborts. It uses the default collector. Its side table is
  allocated outside the collector, so it does not change what is retained (Bug 537).

## Unsupported combinations

These are listed in the lane file and copied into every summary:

- **ASan or TSan with a collector.** The compiler rejects `TINOX_GC=tinox` together with `-DTINOX_NO_GC`, and Boehm does not work with either sanitizer.
- **`foreign_threads` under ASan or TSan.** Without a collector there is nothing to attach to, and `tinox_thread_attach` returns 1. `extern_ffi` covers the ABI instead.
- **Generated code under TSan.** Only the runtime is instrumented.
- **`// requires: collector` e2e cases under ASan.** They measure garbage collection and are skipped, visibly and explicitly allowed; the checked lane runs them.
- **Full e2e under TSan.** It takes about 26 minutes, and `gc_telemetry` needs a collector.
- **The checked runtime with Boehm.** Not qualified; only the default collector is.
- **Leak detection.** Not possible without freeing.

## Findings and private triage

Raw reports stay in the lane directory and are not uploaded. The weekly `deep-checks`
workflow uploads only `qualification.json`, which carries hashes and sanitizer kinds,
not stack traces or inputs. Triage a report from a re-run on a trusted machine, and use the
private process in [SECURITY.md](../SECURITY.md) when it could be a vulnerability.

A finding is accepted only by adding an entry to `known_findings`: a regular expression that
matches the report, the issue that tracks it, and a reason. Anything else fails the lane.

## Bugs the first qualification runs found

Running the representative suites under each mode for the first time found three runtime
bugs, all fixed before the lanes were enabled:

- **Bug 535** (stack-use-after-scope, ASan). `tinox_limit_env` printed a dead stack buffer for a malformed `tinox.limits.*` property.
- **Bug 536** (data race, TSan). The service signal flag was a `volatile sig_atomic_t`, read from the watchdog thread.
- **Bug 537** (retention, checked). The heap-kind registry lived in the GC heap and kept every array and map alive.
