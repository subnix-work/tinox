# Collector roots and object lifetimes (#795)

Tinox ships two conservative collectors: its own (the default) and Boehm (`TINOX_GC=boehm`).
This page lists where each collector looks for references, which native ownership patterns are
not supported, and how `crates/tinox/tests/gc_roots.rs` checks both collectors against the same
deterministic workloads.

## Root inventory

A managed object stays alive while a reference to it is stored in one of these places. Each kind
has a fixture in `tests/fixtures/gc_roots` (`Main.tnx`, `roots.c`, `gcrootlib.c`).

| Root kind | Where the reference lives | Fixture |
| --- | --- | --- |
| Stack | a local variable of a running Tinox or native function | `stack`, `attached-stack` |
| Register | a value held in a register across a collection | `native-register` |
| Closure | the captured environment of a lambda | `closure` |
| Task argument | the arguments of a `spawn`ed call, while the task runs | `task-argument` |
| Task result | the value a task returns, until it is awaited | `task-result` |
| Executor queue | a job that is still waiting in an executor's queue | `queued-jobs` |
| Resized container | a `List` or `Map` whose buffer is reallocated during collections | `resize-list`, `resize-map` |
| Executable global | a global in the program, including native `static` variables | `native-global` |
| Thread-local storage | `__thread` / `_Thread_local` in the executable, on any thread, including attached foreign threads | `attached-tls`, `main-executable-tls` |
| Shared-library global | a writable global of a loaded shared library | `shared-library-global` |
| Shared-library TLS | `_Thread_local` storage of a shared library, on any thread | `shared-library-tls`, `main-shared-library-tls` |
| Heap object | a field or element of another live managed object, including cycles | `cycle` |

The collectors find these roots in different ways:

- The **Tinox collector** scans:
  - the executable's data and bss (`__data_start.._end`);
  - the writable segments of every loaded shared library, without their read-only-after-relocation
    `PT_GNU_RELRO` part, re-read before each collection so `dlopen`/`dlclose` are reflected;
  - the registers of every thread;
  - each thread's stack from its stack pointer upwards;
  - each thread's static TLS blocks: the executable's and those of the shared libraries loaded when
    the thread registered.
- **Boehm** scans:
  - the data segments of the executable and the shared libraries;
  - the thread stacks;
  - the static TLS of threads that pthread created, which glibc places inside the stack block;
  - the main thread's static TLS blocks, which the runtime registers once at startup.

Unreachable cycles are reclaimed by both collectors. The `unreachable-cycle` probe drops a ring of
50,000 nodes, about 5.5–7 MB. Afterwards at most about 0.26 MB of live heap remains.

## Unsupported native ownership patterns

**Never keep the only reference to a managed object in any of these places.** The collector does
not see it there and frees the object; the native code then holds a dangling pointer.

| Pattern | Why it is not a root | Probe |
| --- | --- | --- |
| Memory from `malloc`/`calloc`, C++ objects, a C queue | heap memory outside the collector is never scanned | `malloc-held` |
| Hidden pointers (XOR-ed, tagged in the high bits, compressed, stored as an offset) | a conservative scan only recognizes words that point into an object | `hidden-pointer` |
| A thread the runtime did not create and that is not attached | its stack and registers are not scanned, and the thread is not stopped during a collection | #799, `docs/gc-thread-stress.md` |
| TLS of a library loaded with `dlopen` after a thread registered (or, under Boehm, after startup on the main thread) | the TLS block is allocated lazily and is not in the root set | not probed |
| Memory mapped by the program itself (`mmap`, shared memory) | not part of any scanned segment | not probed |

To hand native code a long-lived reference, keep the object reachable from Tinox as well, for
example in a field or a list, or give native code an `Int64` handle instead of the pointer. The
FFI section of `docs/SPEC.md` gives the same rule.

## Conservative retention

Both collectors are conservative. A stale word on a stack or in a scanned segment that happens to
point into an unreferenced object keeps that object alive. The probes tolerate this:

- Each probe stores 16 objects of 4 MiB, on a thread that is joined before the measurement.
- A location the fixture can read back (library global, TLS) counts as a root only if all 16
  objects are still intact after one more collection and scrub. Anything less means objects of a
  rooted location were lost, and the run fails. The live-byte count is not used here: other
  objects freed between the two measurements can lower it by several objects.
- The other locations (malloc'd memory, hidden pointers, the control) cannot be read safely. Fewer
  than 8 retained means "not a root".
- The unreachable-cycle check keeps the best of three rings. One stale word into a ring keeps the
  whole cycle alive, so a single ring can be retained by chance; this happened in about 1 of 160
  runs with the Tinox collector.

On the control probe, which keeps 16 objects referenced from nowhere, Boehm retains 0 and the Tinox
collector up to 5. Bug 553 (#958) tracks this difference.

## Running the audit

`cargo test --release -p tinox --test gc_roots` builds the fixture for both collectors. It also
builds `libgcrootlib.so` as a real shared library and links it via `[native]` with
`rpath = ["$ORIGIN"]`. Each collector then runs with 10 seeds (`TINOX_GC_ROOTS_RUNS` changes the
count).

A run fails on any of the following:

- a timeout (60 s) or a non-zero exit;
- a root checksum that differs from the oracle in the test, which is computed from the same
  Park-Miller sequences;
- a probe that disagrees with the inventory above;
- an unreachable ring that keeps more than a quarter of its size alive.

Every run is written to `target/qualification/gc-roots/results.json`. That file records the seed,
the outcome and every probe's retained and intact counts. CI keeps it as an artifact on x86-64
(the `test` lane) and on native ARM64 (the `arm64-services` lane).

To replay a run:

```sh
TINOX_GC_ROOTS_SEED=<seed> TINOX_GC_ROOTS_RUNS=1 cargo test --release -p tinox --test gc_roots
```

The audit fails against the runtime it replaced:

- **Tinox collector:** `shared-library-global` and `main-shared-library-tls` are `not-rooted`
  (Bug 551, #956).
- **Boehm:** `main-executable-tls` and `main-shared-library-tls` are `not-rooted` (Bug 552, #957).

## Published run

The run is on x86-64, base seed 795000, seeds base to base + 39 per collector, 2,000 items per
root kind. The ARM64 results come from the CI artifact.

| Collector | Passed | Median ms | Max ms | Root checksums equal to the oracle | Rooted probes intact | Control retained (of 16) |
| --- | --- | --- | --- | --- | --- | --- |
| tinox | 40/40 | 786 | 961 | 480/480 | 200/200 | 0–5 |
| boehm | 40/40 | 399 | 405 | 480/480 | 200/200 | 0 |

The `malloc-held` and `hidden-pointer` probes were `not-rooted` in all 80 runs. The live-byte
count of a rooted probe can read 12–15 instead of 16 because other objects are freed between the
two measurements. The read-back confirmed every object intact.
