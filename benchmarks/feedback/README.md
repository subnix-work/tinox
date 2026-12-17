# Cold, warm and incremental compiler feedback (#821)

`run.py` measures `tinox check` and `tinox build` through the real CLI on three projects. Each sample runs in an
isolated copy with private cache directories. Timing follows the #819 conventions: every sample is kept, and the
tables show medians with min–max. Per-stage timings come from `TINOX_TIMINGS=1` and cache events from
`TINOX_CACHE_TRACE=1`.

| Project | What it is |
|---|---|
| small-cli | a two-file `@Command` program |
| service | `examples/reference_crud_inventory`: REST, OIDC, ORM, migrations and installed packages; 8 project files plus 135 package files |
| large | generated, 163 files in total: `src/Main`, a leaf module, a shared module imported by every module, 120 densely connected modules (each imports the next 8), and 40 test files in `tests/`. `check` runs project-wide, the #704 case. |

| Scenario | Meaning |
|---|---|
| uncached | all caches off (`TINOX_FRONTEND_CACHE/BUILD_CACHE/RUNTIME_CACHE=0`) |
| cold | caches on but empty, including the C runtime object |
| warm | unchanged since the previous run |
| forced | `build --force` |
| leaf-edit | a body edit in a file only the entry imports |
| shared-edit | a body edit in the file every module depends on |

Every edit writes content no earlier sample wrote, so each one is a real invalidation. Every scenario except
cold starts with a populated runtime object cache.

Each cached run is followed by the same command on the same inputs, in the same directory, with every cache
disabled. Exit status, normalized diagnostics, executable sha256 and the program's output must match. The same
directory is needed because executables embed the project path.

The new stages are `llvm-verify`, `llvm-opt`, `llvm-llc`, `runtime`, `link` and `build-fingerprint` (added for
this issue in `compile_ll_to_exe_configured` and `compile_file`). They separate:

- checking (`visibility`, which includes parse and imports, plus `typecheck`);
- generation (`backend`, i.e. IR codegen);
- LLVM;
- runtime compilation;
- linking;
- cache bookkeeping.

Reproduce:

```sh
cargo build --release
python3 benchmarks/feedback/run.py --out results.json --samples 5   # ~25 minutes
python3 benchmarks/feedback/report.py results.json
```

Machine: AMD Ryzen 9 9950X3D (32 logical CPUs), Linux 7.3.8, tinox 2.9.11 built from this branch, with the
Bug 525 fix (#893) included.

## Results

#### Wall time (ms, median of samples, min–max)

| Project | Command | uncached | cold | warm | forced | leaf-edit | shared-edit |
|---|---|---|---|---|---|---|---|
| small-cli | check | 1.1 (1–2) | 1.1 (1–1) | 0.6 (1–1) | – | 1.0 (1–1) | 1.1 (1–1) |
| small-cli | build | 4,076 (4,054–4,080) | 4,443 (4,434–4,497) | 108 (106–109) | 314 (310–320) | 318 (314–321) | 317 (316–326) |
| service | check | 99 (99–102) | 100 (98–102) | 78 (76–79) | – | 91 (90–92) | 95 (94–96) |
| service | build | 4,696 (4,681–4,748) | 5,077 (5,072–5,084) | 205 (202–206) | 691 (689–711) | 701 (698–705) | 704 (699–714) |
| large | check | 285 (282–286) | 282 (282–286) | 89 (88–91) | – | 95 (94–97) | 278 (278–279) |
| large | build | 4,294 (4,256–4,298) | 4,656 (4,652–4,712) | 128 (125–133) | 429 (426–432) | 431 (427–442) | 540 (537–549) |

#### Stages


**small-cli, `check`** (median ms of the stage's summed calls)

| Stage | uncached | cold | warm | leaf-edit | shared-edit |
|---|---|---|---|---|---|
| parse+imports+visibility | 0.3 | 0.4 | 0.0 | 0.2 | 0.3 |
| program typecheck | 0.1 | 0.1 | 0.0 | 0.1 | 0.1 |

**service, `check`** (median ms of the stage's summed calls)

| Stage | uncached | cold | warm | leaf-edit | shared-edit |
|---|---|---|---|---|---|
| parse+imports+visibility | 47 | 46 | 37 | 41 | 44 |
| program typecheck | 9.8 | 11 | 1.2 | 11 | 11 |

**large, `check`** (median ms of the stage's summed calls)

| Stage | uncached | cold | warm | leaf-edit | shared-edit |
|---|---|---|---|---|---|
| parse+imports+visibility | 154 | 155 | 14 | 17 | 154 |
| program typecheck | 51 | 60 | 13 | 15 | 60 |

**small-cli, `build`** (median ms of the stage's summed calls)

| Stage | uncached | cold | warm | forced | leaf-edit | shared-edit |
|---|---|---|---|---|---|---|
| build-cache fingerprint | 0.0 | 214 | 84 | 84 | 85 | 85 |
| parse+imports+visibility | 0.4 | 0.4 | 0.1 | 0.1 | 0.3 | 0.4 |
| program typecheck | 0.1 | 0.1 | 0.0 | 0.0 | 0.2 | 0.1 |
| annotations | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 |
| codegen (IR) | 0.3 | 0.3 | 0.3 | 0.3 | 0.3 | 0.3 |
| LLVM verify | 5.2 | 5.5 | 0.0 | 5.6 | 5.1 | 5.1 |
| LLVM opt | 6.3 | 5.6 | 0.0 | 5.5 | 5.4 | 7.0 |
| LLVM llc | 7.1 | 6.5 | 0.0 | 7.2 | 7.5 | 7.9 |
| runtime object | 4,018 | 4,067 | 0.0 | 69 | 70 | 70 |
| link | 23 | 23 | 0.0 | 24 | 23 | 23 |

**service, `build`** (median ms of the stage's summed calls)

| Stage | uncached | cold | warm | forced | leaf-edit | shared-edit |
|---|---|---|---|---|---|---|
| build-cache fingerprint | 0.0 | 216 | 87 | 88 | 88 | 87 |
| parse+imports+visibility | 50 | 48 | 40 | 40 | 43 | 47 |
| program typecheck | 9.7 | 11 | 1.2 | 1.2 | 11 | 11 |
| annotations | 0.1 | 0.1 | 0.1 | 0.1 | 0.1 | 0.1 |
| codegen (IR) | 8.1 | 8.0 | 8.3 | 8.4 | 8.0 | 8.0 |
| LLVM verify | 18 | 19 | 0.0 | 19 | 18 | 18 |
| LLVM opt | 105 | 106 | 0.0 | 106 | 105 | 105 |
| LLVM llc | 162 | 164 | 0.0 | 164 | 164 | 163 |
| runtime object | 4,253 | 4,307 | 0.0 | 72 | 71 | 72 |
| link | 28 | 27 | 0.0 | 27 | 27 | 27 |

**large, `build`** (median ms of the stage's summed calls)

| Stage | uncached | cold | warm | forced | leaf-edit | shared-edit |
|---|---|---|---|---|---|---|
| build-cache fingerprint | 0.0 | 215 | 87 | 87 | 85 | 87 |
| parse+imports+visibility | 112 | 114 | 9.2 | 9.2 | 13 | 116 |
| program typecheck | 2.4 | 2.9 | 0.9 | 0.9 | 3.1 | 3.0 |
| annotations | 0.0 | 0.0 | 0.1 | 0.1 | 0.0 | 0.0 |
| codegen (IR) | 2.7 | 2.5 | 2.5 | 2.7 | 2.5 | 2.7 |
| LLVM verify | 8.5 | 9.1 | 0.0 | 8.4 | 8.4 | 7.9 |
| LLVM opt | 32 | 33 | 0.0 | 32 | 32 | 33 |
| LLVM llc | 71 | 70 | 0.0 | 70 | 69 | 70 |
| runtime object | 4,022 | 4,064 | 0.0 | 71 | 71 | 72 |
| link | 24 | 24 | 0.0 | 24 | 24 | 24 |

#### Cache activity (first sample of each cell)

| Project | Command | Scenario | Frontend hits / misses | Build cache | Runtime cache |
|---|---|---|---|---|---|
| small-cli | check | uncached | 0 / 0 (7 disabled) | – | – |
| small-cli | check | cold | 2 / 5 | – | – |
| small-cli | check | warm | 7 / 0 | – | – |
| small-cli | check | leaf-edit | 4 / 3 | – | – |
| small-cli | check | shared-edit | 3 / 4 | – | – |
| small-cli | build | uncached | 0 / 0 (7 disabled) | bypass 2, miss 1 | bypass 1 |
| small-cli | build | cold | 2 / 5 | miss 1 | miss 1 |
| small-cli | build | warm | 7 / 0 | hit 1 | – |
| small-cli | build | forced | 7 / 0 | bypass 1, miss 1 | hit 1 |
| small-cli | build | leaf-edit | 4 / 3 | miss 2 | hit 1 |
| small-cli | build | shared-edit | 3 / 4 | miss 2 | hit 1 |
| service | check | uncached | 0 / 0 (143 disabled) | – | – |
| service | check | cold | 67 / 76 | – | – |
| service | check | warm | 143 / 0 | – | – |
| service | check | leaf-edit | 140 / 3 | – | – |
| service | check | shared-edit | 138 / 5 | – | – |
| service | build | uncached | 0 / 0 (143 disabled) | bypass 2, miss 1 | bypass 1 |
| service | build | cold | 67 / 76 | miss 1 | miss 1 |
| service | build | warm | 143 / 0 | hit 1 | – |
| service | build | forced | 143 / 0 | bypass 1, miss 1 | hit 1 |
| service | build | leaf-edit | 140 / 3 | miss 2 | hit 1 |
| service | build | shared-edit | 138 / 5 | miss 2 | hit 1 |
| large | check | uncached | 0 / 0 (3030 disabled) | – | – |
| large | check | cold | 2663 / 367 | – | – |
| large | check | warm | 3030 / 0 | – | – |
| large | check | leaf-edit | 3026 / 4 | – | – |
| large | check | shared-edit | 2826 / 204 | – | – |
| large | build | uncached | 0 / 0 (370 disabled) | bypass 2, miss 1 | bypass 1 |
| large | build | cold | 123 / 247 | miss 1 | miss 1 |
| large | build | warm | 370 / 0 | hit 1 | – |
| large | build | forced | 370 / 0 | bypass 1, miss 1 | hit 1 |
| large | build | leaf-edit | 366 / 4 | miss 2 | hit 1 |
| large | build | shared-edit | 246 / 124 | miss 2 | hit 1 |

#### Agreement with cache-disabled runs

135 of 135 cached samples matched the cache-disabled run of the same inputs in exit status, diagnostics, executable sha256 and program output.

#### Duplicate diagnostics

| Project | Diagnostic lines (check) | Distinct |
|---|---|---|
| small-cli | 0 | 0 |
| service | 0 | 0 |
| large | 1 | 1 |

**large import closures:** 41 entry programs (src/Main plus each test) over 163 project files; their closures add up to 2,663 files, i.e. 2,500 file visits beyond one per file.

## Findings

1. **Bug 525 (#893), found and fixed while setting this up.**
   - An unchanged rebuild of almost any real program missed the build cache. The IR, which is the cache key,
     emitted string constants and lambda captures in `HashMap` order and so differed between compiler processes.
   - Before the fix, warm builds cost 313 ms (small-cli) and 690 ms (service). After it they are cache hits (see
     `warm`).
   - All measurements here include the fix.
2. **A cache hit is dominated by bookkeeping, not compilation.**
   - A warm build does almost no frontend or backend work. 84 ms of its 108 ms (small-cli) are
     `build-fingerprint`: hashing the toolchain binaries and their loaded libraries (`cc`, `llc`, `opt`, `ld`, and
     `ldd` on each).
   - A build after an edit pays that again, plus ~70 ms for the runtime-object cache lookup (`runtime` on a hit),
     which fingerprints the C toolchain too.
   - For small-cli edits that is 155 of 317 ms, about half; LLVM and linking together are ~40 ms.
   - Memoizing the toolchain fingerprint, for example by path, size and mtime within a cache entry, is the largest
     available win for incremental builds of small and medium projects. It is not implemented here.
3. **The runtime object is the cold-start cost.**
   - Compiling `runtime.c` takes ~4 s and dominates every cold or uncached build.
   - The runtime cache removes it for every later build.
   - The generated program's own LLVM time is small by comparison: opt + llc take 0.1 s (large) to 0.3 s (service).
4. **Checking.**
   - Warm `check` of the large project is 3× faster than cold.
   - A leaf edit stays close to warm: only the edited file's parse/visibility and one program check miss.
   - A body-only edit of the shared module costs as much as a cold check. Visibility keys include the full source
     of every prelude (the conservative rule in `crates/tinox-typecheck/src/cache.rs`, see #559), so the edit
     invalidates the visibility entry of every importing file and all 41 entry programs. Reducing this would need
     signature-only dependency keys.
   - For the service, `check` is dominated by visibility over its 135 installed package files, even when warm
     (37 ms of 78 ms).
5. **#704's remaining work, verified on the large project.**
   - Per-file work is deduplicated: visibility and parse misses equal the 163 unique files on a cold run, and the
     shared module's finding is reported exactly once.
   - What #704 deliberately keeps per entry is still visible. The 41 entry programs (src/Main and the 40 tests)
     each run their own whole-program typecheck, over closures that add up to 2,663 files: 2,500 file visits
     beyond one per file, served from the parse cache (the 2,663 parse hits on a cold check). That costs 61 ms
     cold and 13 ms warm.
6. **Correctness.**
   - Every cached sample produced the same exit status, diagnostics, executable bytes and program output as a
     cache-disabled run of the same inputs.
   - No duplicate diagnostics were observed.
   - Warnings are missing from `--message-format=json` (Bug 524, #892, open). This does not affect these text-mode
     comparisons.

## Limitations

- One machine, with five samples per cell.
- The generated large project has very simple method bodies, so codegen and LLVM are cheap relative to a real
  project of that size.
- The service's packages are already installed, so `tinox install` is not measured.
