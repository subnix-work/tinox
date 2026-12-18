# Tinox C ABI and ownership contract (#800)

Native code integrates with Tinox in two directions. Tinox calls C through `extern fn` (see
SPEC.md "Foreign Function Interface"). C calls the runtime through the functions declared in
`runtime/runtime.h`. Native sources listed under `[native] sources` get the runtime directory on
their include path; for `[native] objects` built elsewhere, pass `-I <tinox share dir>` yourself.
This page is the contract for both directions.

## ABI version

`runtime.h` defines `TINOX_ABI_VERSION` (currently **1**), and the runtime exports
`int64_t tinox_abi_version(void)`.

- **Incompatible changes.** The version increases with every incompatible change to a
  declaration in `runtime.h`, that is, a removed function or a changed signature.
- **Additions.** Adding a function keeps the version.
- **What to check.** Native code should check the header at compile time and the linked runtime
  at start-up:

```c
#include "runtime.h"
#if TINOX_ABI_VERSION != 1
#error "built for Tinox C ABI 1"
#endif
...
if (tinox_abi_version() != TINOX_ABI_VERSION) abort();
```

`runtime/abi.txt` records the declarations of the current version. `python3 scripts/c_abi.py check`,
run by `crates/tinox/tests/c_abi.rs` in `make check` and on the native ARM64 lane, fails when:

- a declaration was added, removed or changed without updating the record. A removal or change
  also requires a higher `TINOX_ABI_VERSION`;
- `runtime.c` no longer compiles with the header force-included, for each collector. This means a
  definition's type differs from its declaration;
- a declared function is not a global symbol of the compiled runtime. This happens when it became
  `static`, was renamed or was removed.

After an intended change, bump the version if needed (also in `tinox_abi_version()` in
`runtime.c`), then run `python3 scripts/c_abi.py bless`.

Only the functions in `runtime.h` are public. Every other symbol of the runtime, including the
`tinox_*` builtins the compiler calls, is internal and may change in any release.

## Supported platforms and collectors

The contract is verified on these platforms:

- **Architecture and ABI.** Native x86-64 and ARM64 Linux (glibc), System V calling convention.
- **Collectors.** The Tinox collector (the default) and Boehm (`TINOX_GC=boehm`).

`TINOX_NO_GC` builds keep the same ABI but never collect.

## Scalars

| Tinox | C | At the call |
|-------|---|-------------|
| `Int8` / `UInt8` | `int8_t` / `uint8_t` | sign- / zero-extended (`signext` / `zeroext`) |
| `Int16` / `UInt16` | `int16_t` / `uint16_t` | sign- / zero-extended |
| `Int32` / `UInt32` | `int32_t` / `uint32_t` | |
| `Char` | `uint32_t` Unicode scalar value | |
| `Int64` / `UInt64`, enums | `int64_t` / `uint64_t` | |
| `Float32` / `Float64` | `float` / `double` | |
| `Bool` | `bool` (`_Bool`) | zero-extended |
| `Nothing` (return only) | `void` | |

Width and signedness hold in both directions, for arguments as well as returns. The fixture checks
the extreme values of each type, and a call that mixes integer and floating point arguments.

## Strings and heap objects

- **Borrowed strings (Tinox to C).** A `String` argument is a `const char*` to NUL-terminated
  UTF-8, valid only for the duration of the call. C must copy it before returning if it needs the
  text later. Embedded NUL bytes cannot cross the boundary.
- **Adopted strings (C to Tinox).** A returned `char*` becomes the `String` without a copy. It
  must be NUL-terminated and valid for as long as the value lives, so return either a
  literal/static string or memory from `tinox_alloc`. Memory from `malloc` is never freed by the
  collector, and freeing it from C afterwards leaves the `String` dangling.
- **Retained objects.** C may keep a pointer to Tinox heap memory (from `tinox_alloc`,
  `tinox_string_concat` and so on) only where the collector looks for it:
  - Allowed: the stack of an attached thread, and static or global variables of code linked into
    the executable (`[native] sources` / `objects`). Both collectors scan the executable's data
    segment.
  - Not allowed: `malloc` memory, C++ objects, or the data of a shared library. There the object
    can be reclaimed and reused; the fixture's negative check showed exactly that on both
    collectors. Copy the data out, or keep an `Int64` handle on the Tinox side instead.
- **Heap objects.** Classes, `List<T>`, `Map<K,V>` and `Array` are opaque pointers with
  Tinox-internal layouts. Only runtime functions may read them.
- **No direct collector calls.** Use `tinox_alloc` rather than calling a collector directly.
  Native code that uses the Boehm API itself requires a `TINOX_GC=boehm` build.

## Threads

- **Runtime threads.** `tinox_main` runs on the process main thread. `spawn`ed tasks and
  executor workers are threads the collector already knows.
- **Blocking calls.** An `extern fn` may block for as long as it likes, but it must tolerate
  `EINTR`, because the collector interrupts blocked threads with signals.
- **Foreign threads.** A thread created outside the runtime must call `tinox_thread_attach()`
  before it allocates Tinox heap memory or holds a pointer into it, and `tinox_thread_detach()`
  before it exits. Attach returns:
  - `0` when this call attached the thread;
  - `1` when the collector already knew the thread (nothing to undo);
  - a negative value when there is no thread support.

  Calls nest. Without attaching, a collection neither scans nor stops the thread.

## Unsupported forms

The following are compile-time errors at the `extern fn`. The error names the type and suggests
wrapping the C function in one with a supported signature:

- function types (a Tinox closure is not a C function pointer);
- tuples, nullable types, `Channel`/`Task` handles, and `Nothing` as a parameter;
- variadic functions, structs by value, and out-pointers. These have no Tinox syntax; wrap them.

**Callbacks.** Calls from C back into Tinox are not supported in any form (#488): no Tinox
function or closure can be passed as a C function pointer, and C cannot invoke Tinox code on any
thread. Use a polled queue instead: Tinox asks the library for the next event.

## Compatibility fixture

`tests/fixtures/c_abi/` holds `abi.c` and `Main.tnx`. `crates/tinox/tests/c_abi.rs` builds them as
follows:

- It compiles `abi.c` with its own `cc -std=c11 -Wall -Wextra -Werror -pedantic` invocation,
  against nothing from Tinox but `runtime.h`.
- It links the object through `[native] objects` and runs the program five times on each
  collector.
- The program covers the ABI version, scalar width and signedness in both directions, borrowed,
  adopted and retained strings (across forced collections), and a C-created thread that attaches
  and allocates while collections run.
