# Runtime memory boundary (#804)

`runtime/runtime.c` supports three collector configurations:

| Configuration | Selected by | Allocation | Thread registration |
| --- | --- | --- | --- |
| Tinox GC | default on Linux x86-64/ARM64 glibc (`-DTINOX_LOCAL_GC`) | `local_allocate` | `pthread_create` redirected to `local_create` |
| Boehm | `TINOX_GC=boehm`, or other targets | `GC_malloc` | `GC_PTHREADS` redirect, plus TLS roots |
| No GC (instrumentation) | `TINOX_CFLAGS=-DTINOX_NO_GC` (sanitizer and fuzz lanes) | `calloc`, never freed | none |

Task, executor and service code reaches collector-managed memory and thread registration only
through the internal `tinox_mem_*` operations. It never tests `TINOX_LOCAL_GC`/`TINOX_NO_GC`
itself:

| Operation | Use |
| --- | --- |
| `tinox_mem_init()` | Once, first thing in `main`, before any allocation on the main thread (collector start, foreign-thread support, main-thread roots). |
| `tinox_mem_thread_enter()` | First thing on a runtime-created thread that runs Tinox code: registers its thread-local roots. |
| `tinox_mem_thread_exit()` | Last thing on that thread, after its final Tinox allocation: removes those roots before glibc frees its TLS block. |
| `tinox_mem_alloc(n)` / `tinox_mem_alloc_atomic(n)` | Zeroed, traced or pointer-free memory. |
| `tinox_mem_collect()` | A full collection; a no-op without a collector. Backs `Debug::gcCollect`. |
| `tinox_mem_collector()` | `"tinox"`, `"boehm"` or `"none"`. |

Current consumers are the `spawn` trampoline, executor workers, the service coordinator, `main`
and `gcCollect`. The operations are `static` and are not part of the public ABI. Foreign threads keep
using the public `tinox_thread_attach`/`tinox_thread_detach` from `runtime.h`.

## Standalone runtime distribution

A compiler prefers a runtime shipped with it. The lookup order is:

1. `TINOX_RUNTIME_PATH`;
2. `<prefix>/share/tinox/runtime.c`;
3. the release-archive layout `<bin>/runtime.c` (with `runtime.h` beside it);
4. the build machine's checkout;
5. `/usr/share/tinox/runtime.c`.

Before Bug 545 (#941), step 3 was missing, so an extracted archive used a checkout or an older
system runtime. `TINOX_CACHE_TRACE=1` prints the chosen `runtime source`. The runtime object cache
is keyed by the preprocessed source and flags, so any change to the shipped `runtime.c` is a
cache miss.

## Verification

`crates/tinox/tests/runtime_memory_boundary.rs` checks three things:

- **Equivalence.** `tests/fixtures/memory_boundary` (8 allocating tasks, a scoped task, collections
  and shutdown) produces identical output in all three configurations, 5 runs each. Each binary
  links the expected collector. The no-GC build still links libgc, but never calls it.
- **ABI.** Every function declared in `runtime.h` is defined by the runtime object in every
  configuration, and no `tinox_mem_*` symbol is exported.
- **Archive.** A staged release archive builds a program with the repository hidden by bwrap.
  The test asserts that the archive's own runtime is used, then a cold cache miss, a warm hit,
  and a miss after `runtime.c` changes.
