# JSON and string processing (#820)

This benchmark measures:

- DTO serialization;
- DTO deserialization;
- generic JSON parsing;
- string construction;
- UTF-8 traversal.

Each operation runs on realistic small and large input with both supported collectors, and every result is
checked by an independent implementation (Python's `json` module and `str`/`bytes` semantics) before its timing
is kept. Optimization proposals are kept separate, at the end of this file.

## Workload

`run.py` generates deterministic inputs:

| Input | Content |
|---|---|
| empty | `{"orders":[]}`, used for validation only |
| small | one order (535 B). Its note contains every text sample. |
| large | 2,000 orders with 0–5 lines each (482 KB) |

The text samples cover:

- ASCII, Latin with diacritics, Greek, Cyrillic, CJK, Hangul, Arabic and Devanagari;
- emoji, including a ZWJ sequence, a skin tone and a flag;
- a combining accent;
- quotes, backslashes, `\t \n \r`, U+0001/U+001F control characters, `</`, and U+2028/U+2029;
- empty strings.

The DTOs (`Catalog` → `List<Order>` → `List<Line>`) have Int64, String, Float64 and Bool fields.

| Operation | What one iteration does | Oracle check |
|---|---|---|
| serialize | `Json::serialize(catalog)` | strict `json.loads` of the output (raw control characters rejected) is structurally equal to the input. Floats are compared to 1e-12 relative. |
| deserialize | `Json::deserialize<Catalog>(text)` and a sum over ids, quantities, flags and UTF-8 byte lengths | the same sum computed in Python |
| parse | `Json::parse(text)` and a full traversal via `asTable`/`keys`/`asList` | the same traversal in Python |
| concat | report text built as `s = s + …` on one growing string | byte-identical to Python's construction |
| join | the same report built as a list of parts and `join("")` | byte-identical |
| utf8 | `len()` (bytes), `Unicode::codePointCount`, the sum of `Unicode::codePoints` and `chars().len()` over all text fields | `len(s.encode())`, `len(s)`, `sum(map(ord, s))` |

`Main.tnx` runs one operation per process. After setup and one validated operation, it runs a warm-up round and
five timed rounds of at least 200 ms each, counting iterations with `Time::now`; the rounds are long because that
clock has millisecond resolution. Each round reports:

- the iterations;
- the elapsed time;
- `Debug::gcAllocatedBytes` and `Debug::gcCollections` deltas.

The process also reports VmHWM (peak RSS) after setup and at the end. VmHWM is read inside the program because a
forked child's `ru_maxrss` includes the Python parent's pages. Since Linux 6.2 it is derived from per-CPU
counters, so values are accurate to about ±0.5 MiB.

The harness interleaves collectors and operations and runs 5 processes per cell. Both executables are built with
`--force` from the same source and differ only in `TINOX_GC`. Profiles are callgrind instruction counts restricted
to `Main_once`, which excludes setup.

```sh
cargo build --release
python3 benchmarks/json_string/run.py run --out results.json        # ~4 minutes
python3 benchmarks/json_string/run.py profile --out-dir profiles    # ~2 minutes, needs valgrind
python3 benchmarks/json_string/run.py report results.json
```

Machine: AMD Ryzen 9 9950X3D, Linux 7.3.8, tinox 2.9.11 at `f7780fcd`, which includes the fixes for Bug 526 and
Bug 527 below. The input hashes and both binary hashes are in [results.json](results.json), which also holds every
raw round of every process. The profiles are in [profiles/](profiles/).

## Results

Oracle agreement: 156 of 156 checks (36 validation runs over empty, small and large input plus every timed process).

| Operation | Input | Collector | Time per op, median (IQR) | min–max | CV of process medians | Allocated per op | Collections per 1000 ops | Peak RSS, median (max) | RSS growth while timed |
|---|---|---|---|---|---|---|---|---|---|
| serialize | small | boehm | 2.8 µs (2.7 µs–2.9 µs) | 2.6 µs–3.8 µs | 6.2% | 7,088 B | 16.67 | 8.9 MiB (8.9) | 0.6 MiB |
| serialize | small | tinox | 1.3 µs (1.2 µs–1.3 µs) | 1.2 µs–1.4 µs | 2.3% | 6,017 B | 5.65 | 7.9 MiB (7.9) | 1.0 MiB |
| serialize | large | boehm | 2.30 ms (2.25 ms–2.34 ms) | 2.22 ms–2.39 ms | 1.6% | 4,332,557 B | 500.00 | 20.1 MiB (20.1) | 4.9 MiB |
| serialize | large | tinox | 2.14 ms (2.12 ms–2.16 ms) | 2.09 ms–2.22 ms | 1.2% | 2,610,559 B | 500.00 | 18.0 MiB (19.2) | 5.5 MiB |
| deserialize | small | boehm | 1.3 µs (1.2 µs–1.3 µs) | 1.2 µs–1.3 µs | 2.4% | 1,920 B | 4.35 | 8.7 MiB (8.7) | 0.5 MiB |
| deserialize | small | tinox | 790 ns (780 ns–802 ns) | 776 ns–810 ns | 1.2% | 1,382 B | 1.32 | 8.4 MiB (8.5) | 1.6 MiB |
| deserialize | large | boehm | 2.13 ms (1.96 ms–2.23 ms) | 1.90 ms–2.28 ms | 6.3% | 3,513,071 B | 500.00 | 22.7 MiB (22.8) | 8.5 MiB |
| deserialize | large | tinox | 2.36 ms (2.28 ms–2.42 ms) | 2.18 ms–2.61 ms | 1.6% | 2,246,677 B | 35.29 | 229.3 MiB (257.9) | 216.2 MiB |
| parse | small | boehm | 1.4 µs (1.4 µs–1.4 µs) | 1.3 µs–1.5 µs | 1.2% | 2,128 B | 4.84 | 8.7 MiB (8.7) | 0.5 MiB |
| parse | small | tinox | 1.5 µs (1.5 µs–1.5 µs) | 1.4 µs–1.6 µs | 1.6% | 1,534 B | 0.41 | 65.7 MiB (71.2) | 59.0 MiB |
| parse | large | boehm | 2.46 ms (2.42 ms–2.48 ms) | 2.20 ms–2.56 ms | 4.5% | 3,894,540 B | 500.00 | 22.7 MiB (22.8) | 8.5 MiB |
| parse | large | tinox | 2.72 ms (2.54 ms–3.00 ms) | 1.90 ms–3.79 ms | 6.0% | 2,514,277 B | 14.93 | 737.5 MiB (909.3) | 724.0 MiB |
| concat | small | boehm | 616 ns (609 ns–628 ns) | 551 ns–668 ns | 1.8% | 1,920 B | 4.26 | 8.7 MiB (8.7) | 0.5 MiB |
| concat | small | tinox | 219 ns (218 ns–220 ns) | 218 ns–222 ns | 0.5% | 1,657 B | 1.58 | 8.2 MiB (8.3) | 1.4 MiB |
| concat | large | boehm | 136.50 ms (131.50 ms–139.00 ms) | 122.50 ms–147.00 ms | 3.3% | 939,977,640 B | 675,000.00 | 15.7 MiB (15.8) | 1.0 MiB |
| concat | large | tinox | 438.00 ms (434.00 ms–450.00 ms) | 430.00 ms–460.00 ms | 1.9% | 939,726,688 B | 284,000.00 | 16.2 MiB (16.3) | 1.3 MiB |
| join | small | boehm | 261 ns (257 ns–266 ns) | 250 ns–319 ns | 2.0% | 640 B | 1.43 | 8.7 MiB (8.7) | 0.5 MiB |
| join | small | tinox | 119 ns (118 ns–120 ns) | 117 ns–123 ns | 0.9% | 523 B | 0.49 | 8.3 MiB (8.3) | 1.4 MiB |
| join | large | boehm | 198.6 µs (194.6 µs–200.2 µs) | 188.5 µs–205.3 µs | 1.1% | 445,535 B | 250.00 | 13.8 MiB (13.8) | 0.7 MiB |
| join | large | tinox | 319.6 µs (319.0 µs–320.5 µs) | 314.0 µs–326.8 µs | 0.5% | 394,966 B | 125.00 | 15.2 MiB (16.4) | 4.4 MiB |
| utf8 | small | boehm | 5.5 µs (5.5 µs–5.6 µs) | 5.3 µs–5.8 µs | 1.5% | 8,512 B | 20.62 | 8.8 MiB (8.9) | 0.6 MiB |
| utf8 | small | tinox | 3.8 µs (3.8 µs–3.8 µs) | 3.7 µs–4.0 µs | 0.4% | 4,911 B | 4.67 | 8.8 MiB (8.8) | 2.0 MiB |
| utf8 | large | boehm | 2.31 ms (2.18 ms–2.42 ms) | 2.15 ms–2.48 ms | 5.2% | 3,840,312 B | 1,000.00 | 17.2 MiB (21.1) | 0.5 MiB |
| utf8 | large | tinox | 2.89 ms (2.85 ms–2.93 ms) | 2.63 ms–3.05 ms | 1.7% | 2,197,314 B | 500.00 | 29.8 MiB (34.6) | 15.7 MiB |

The variance columns:

- IQR and min–max are taken over all 25 timed rounds per cell.
- CV is the spread between the 5 process medians.

All cells except `deserialize large/boehm` (6.3%), `serialize small/boehm` (6.2%) and `parse large/tinox` (6.0%)
vary by less than 5.5% between processes.

## Correctness findings

The oracle found two output bugs. Both are fixed, and the measurements above include the fixes.

- **Bug 526 (#896)** — `Json::serialize` and `Json::stringify` wrote U+0001–U+001F (other than `\t\n\r`) raw.
  The output was invalid JSON that strict parsers reject. Tinox's own lenient parser had hidden it.
- **Bug 527 (#898)** — JSON floats were written with `%g`, which keeps 6 significant digits: `48059.14` became
  `48059.1` and `123456789.123` became `1.23457e+08`. They are now written in the shortest form that round-trips.

Two related problems remain open:

- **Bug 528 (#900)** — NaN and ±Infinity are written as bare `nan`/`inf`. This needs a design decision.
- **Bug 529 (#901)** — see the first bottleneck below.

After the fixes, every check agrees: 36 validation runs (6 operations × empty, small and large input × 2
collectors) plus all 120 timed processes.

## Measured bottlenecks

1. **The Tinox collector retains large parse trees (Bug 529, #901, open).**
   - With `TINOX_GC=tinox`, `parse large` reaches a median peak RSS of 737 MiB (max 909 MiB), against 22.7 MiB
     with Boehm. `deserialize large` reaches 229 MiB against 22.7 MiB.
   - Only 15 and 35 collections run per 1000 operations (Boehm: 500).
   - The growth is unbounded with run time (2.2 GiB after 3 s). The trees survive explicit full collections.
   - The time per operation is similar for both collectors, so the problem is memory, not speed.
2. **Repeated `+` on a growing string is quadratic.**
   - `concat large` allocates 940 MB per operation to produce a 119 KB report: every `s = s + …` copies the whole
     prefix.
   - It takes 137 ms (Boehm) and 438 ms (Tinox). Tinox spends 75% of instructions in marking and scanning
     (`local_scan`, `mark_drain`, `span_mark`) and 22% in memset/memcpy.
   - Building the same text with `join` takes 0.20 ms and 0.32 ms, 690× and 1,370× faster.
   - For small inputs the difference is about 2×.
3. **Float formatting dominates serialization.**
   - In `serialize large` (Tinox), `printf_fp`, `hack_digit` and `__mpn_divrem` are 28% of instructions; the
     string escaper `jsonBuilderAddString` is 7%.
   - The round-trip float formatting from Bug 527 tries `%.15g` and parses it back with `strtod`, and retries with
     up to 17 digits.
4. **UTF-8 traversal validates the same text twice and allocates per character.**
   - In `utf8 large` (Tinox), `tinoxUtf8Invalid` and `tinox_unicode_require_valid` each cost 6.6%: both
     `Unicode::codePointCount` and `Unicode::codePoints` validate first.
   - `chars()` allocates one string per scalar, which makes allocation the largest single cost
     (`local_allocate_small` 24.5%). The operation allocates 2.2 MB (Tinox) and 3.8 MB (Boehm) per pass over
     157 KB of text.
5. **Collector differences.**
   - Tinox is faster on small inputs: 1.3 µs against 2.8 µs (serialize), 0.79 µs against 1.3 µs (deserialize),
     0.22 µs against 0.62 µs (concat).
   - Boehm is faster on large ones: 2.13 ms against 2.36 ms (deserialize), 2.46 ms against 2.72 ms (parse),
     2.31 ms against 2.89 ms (utf8), 0.20 ms against 0.32 ms (join). Concat is the exception (see 2).
   - Tinox allocates 11–43% fewer bytes per operation, except `concat large`, where both copy the same bytes.
   - The two collectors count allocation differently (see `benchmarks/allocation_elimination`), so the byte
     counts are comparable only within a collector.

## Optimization proposals (not implemented)

- Fix Bug 529 first; it is a resource leak, not a tuning question.
- Concat: either document `join`/a builder for loops, or let the compiler turn `s = s + …` on a local that is
  not aliased into an append on an over-allocated buffer.
- Serialization: replace the `%.Ng`+`strtod` loop with a shortest-round-trip algorithm (Ryu or Grisu-style).
  Output stays byte-identical, so `json_float_precision` keeps guarding it.
- UTF-8: validate once per call chain, or cache validity on the string; give `codePoints` a non-allocating
  counting path.

`results.json` and `profiles/` are the baseline any of these changes should be compared against with
`benchmarks/protocol` (#819).
