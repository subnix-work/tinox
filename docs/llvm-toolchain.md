# LLVM toolchain: verification, fallback and release qualification (#796)

`tinox build` turns the generated LLVM IR into an executable with external tools found on `PATH`:

1. `opt -passes=verify -disable-output app.ll`: the IR verifier, in every build mode.
2. `opt -O3`: Release only.
3. `llc -O3|-O0 -march=<arch> -filetype=obj`.
4. `cc`: compiles the runtime and links.

## How a verifier problem is reported

| Situation | Development build | Qualification build (`--qualify`) | Code |
|---|---|---|---|
| `opt` not on `PATH` | warning, IR not verified, Release without `opt -O3` | error | `TINOX-LLVM-TOOL-MISSING` |
| `opt` exists but cannot be executed (permissions, bad interpreter) | warning, as above | error | `TINOX-LLVM-TOOL-NOT-EXECUTABLE` |
| `opt` runs but does not complete: signal, unknown option or pass, unreadable input, failing `--version` | error | error | `TINOX-LLVM-TOOL-FAILED` |
| `opt` rejects the module: `input module is broken!`, or `<app.ll>:<line>:<col>: error:` | error (a compiler bug) | error | `TINOX-LLVM-VERIFIER` |

**Invalid IR vs. failed run:** a rejected module is told apart from a failed run by `opt`'s exit status 1 together with one of the two messages above, which name the generated module itself. Every other non-zero exit, and any termination by a signal, is a failed invocation. Unit tests in `crates/tinox/src/main.rs` (`llvm_qualification_tests`) pin these messages, taken from opt 23.

**The development fallback is deliberate and never silent.** A development machine without LLVM's `opt` still builds, with one warning per skipped step:

```
warning: generated LLVM IR is not verified: `opt` was not found on PATH (development fallback; `--qualify` makes this an error, see docs/llvm-toolchain.md)
warning: release build without `opt -O3`: `opt` was not found on PATH (development fallback; ...)
```

`llc` and `cc` have no fallback: without them no build succeeds.

## Qualification builds

```sh
tinox build --qualify -o app          # or TINOX_QUALIFY=1 tinox build -o app
```

A qualification build:
- is a Release build; `--debug --qualify` is rejected;
- turns every fallback above into an error;
- bypasses the build cache, since a cached executable may come from a development build that skipped the verifier;
- removes the previous `app` and `app.toolchain.json` before it starts, so a failed qualification build leaves no executable that could be mistaken for its output. It reports the error and exits 1.

**Toolchain record:** a passing qualification build writes `app.toolchain.json`:

```json
{
  "schema_version": 1,
  "ir_verified": true,
  "optimization": "Release",
  "target_triple": "x86_64-unknown-linux-gnu",
  "cc_target": "x86_64-pc-linux-gnu",
  "tools": { "opt": "LLVM version 23.1.7", "llc": "LLVM version 23.1.7", "cc": "cc (GCC) 16.2.1 20260810" },
  "paths": { "opt": "/usr/bin/opt", "llc": "/usr/bin/llc", "cc": "/usr/bin/gcc" },
  "flags": {
    "verify": ["-passes=verify", "-disable-output"],
    "opt": ["-O3"],
    "llc": ["-O3", "-march=x86-64", "-filetype=obj"],
    "runtime_cc": ["-O3", "-DTINOX_LOCAL_GC", "-DTINOX_TLS"],
    "link": ["-lm", "-lpthread", "-lz", "-no-pie", "-lssl", "-lcrypto"]
  }
}
```

The record's contents:
- **`tools`:** the version line of each tool's `--version`.
- **`paths`:** where `PATH` resolved each tool, with symlinks followed (`cc` is usually an alias for gcc or clang).
- **`target_triple`:** the triple the IR is generated for.
- **`cc_target`:** `cc -dumpmachine`.
- **`flags`:** the arguments actually passed. These include the runtime's `-O3`, the collector, TLS and `[native]` flags, and the link libraries.

## Tests and CI evidence

`crates/tinox/tests/llvm_qualification.rs` builds against an isolated toolchain. `PATH` is a directory of symlinks to `/usr/bin` without `opt`, and each case installs its own `opt`:
- absent;
- not executable;
- crashing (SIGSEGV);
- rejecting its arguments;
- the real verifier judging a corrupted module;
- the real one.

Every failing case asserts four things:
- the error code;
- the absence of `Compiled successfully`;
- that the previously present executable is gone;
- that no record was written.

The cache case shows that a cached development build is not reused by a qualification build. The passing case checks the record and copies it to `target/qualification/llvm-toolchain/<arch>.json`.

The native ARM64 lane runs the test and uploads that record as `llvm-toolchain-arm64-*` (`.github/workflows/check.yml`). The x86-64 record comes from the main `make check` lane's test run.
