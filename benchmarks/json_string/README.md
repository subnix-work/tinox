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

Machine: AMD Ryzen 9 9950X3D, Linux 7.3.8, tinox 2.9.11 at `92398d30`, which includes the fixes for Bugs 526,
527 and 529 below. The input hashes and both binary hashes are in [results.json](results.json), which also holds every
raw round of every process. The profiles are in [profiles/](profiles/).

## Results

Oracle agreement: 156 of 156 checks (36 validation runs over empty, small and large input plus every timed process).

| Operation | Input | Collector | Time per op, median (IQR) | min–max | CV of process medians | Allocated per op | Collections per 1000 ops | Peak RSS, median (max) | RSS growth while timed |
|---|---|---|---|---|---|---|---|---|---|
| serialize | small | boehm | 2.8 µs (2.8 µs–2.9 µs) | 2.6 µs–2.9 µs | 1.2% | 7,088 B | 16.67 | 8.9 MiB (8.9) | 0.6 MiB |
| serialize | small | tinox | 1.2 µs (1.2 µs–1.2 µs) | 1.1 µs–1.2 µs | 0.6% | 6,017 B | 5.65 | 7.8 MiB (7.9) | 1.1 MiB |
| serialize | large | boehm | 2.27 ms (2.25 ms–2.28 ms) | 2.22 ms–2.34 ms | 1.4% | 4,332,559 B | 500.00 | 20.1 MiB (20.2) | 4.9 MiB |
| serialize | large | tinox | 2.08 ms (2.06 ms–2.09 ms) | 2.05 ms–2.17 ms | 0.3% | 2,610,559 B | 1,000.00 | 16.9 MiB (17.0) | 3.2 MiB |
| deserialize | small | boehm | 1.2 µs (1.2 µs–1.2 µs) | 1.1 µs–1.3 µs | 0.7% | 1,920 B | 4.35 | 8.7 MiB (8.7) | 0.5 MiB |
| deserialize | small | tinox | 831 ns (820 ns–837 ns) | 802 ns–857 ns | 1.7% | 1,382 B | 1.32 | 8.9 MiB (9.0) | 2.1 MiB |
| deserialize | large | boehm | 1.90 ms (1.84 ms–2.01 ms) | 1.78 ms–2.15 ms | 4.0% | 3,513,087 B | 500.00 | 22.8 MiB (22.8) | 8.5 MiB |
| deserialize | large | tinox | 2.54 ms (2.48 ms–2.62 ms) | 2.45 ms–2.74 ms | 1.9% | 2,246,677 B | 304.88 | 87.3 MiB (108.7) | 71.7 MiB |
| parse | small | boehm | 1.3 µs (1.3 µs–1.3 µs) | 1.2 µs–1.4 µs | 2.3% | 2,128 B | 4.84 | 8.7 MiB (8.8) | 0.5 MiB |
| parse | small | tinox | 929 ns (917 ns–941 ns) | 878 ns–951 ns | 1.1% | 1,534 B | 1.45 | 9.0 MiB (9.0) | 2.1 MiB |
| parse | large | boehm | 2.05 ms (2.03 ms–2.21 ms) | 2.00 ms–2.35 ms | 4.7% | 3,894,541 B | 500.00 | 22.7 MiB (22.8) | 8.5 MiB |
| parse | large | tinox | 3.00 ms (2.96 ms–3.05 ms) | 2.87 ms–3.22 ms | 1.6% | 2,514,277 B | 308.82 | 120.8 MiB (153.6) | 104.8 MiB |
| concat | small | boehm | 615 ns (604 ns–629 ns) | 582 ns–640 ns | 1.6% | 1,920 B | 4.26 | 8.7 MiB (8.7) | 0.5 MiB |
| concat | small | tinox | 219 ns (219 ns–220 ns) | 218 ns–222 ns | 0.4% | 1,657 B | 1.58 | 8.2 MiB (8.3) | 1.5 MiB |
| concat | large | boehm | 135.50 ms (132.50 ms–137.50 ms) | 128.50 ms–145.50 ms | 1.2% | 939,978,088 B | 676,000.00 | 15.2 MiB (15.3) | -0.5 MiB |
| concat | large | tinox | 185.50 ms (180.00 ms–200.00 ms) | 179.00 ms–203.00 ms | 4.9% | 939,726,688 B | 644,500.00 | 14.4 MiB (14.6) | 0.5 MiB |
| join | small | boehm | 258 ns (256 ns–262 ns) | 245 ns–271 ns | 1.7% | 640 B | 1.43 | 8.7 MiB (8.7) | 0.5 MiB |
| join | small | tinox | 120 ns (119 ns–121 ns) | 118 ns–123 ns | 1.1% | 523 B | 0.49 | 8.5 MiB (8.6) | 1.7 MiB |
| join | large | boehm | 199.8 µs (197.8 µs–202.0 µs) | 188.0 µs–209.2 µs | 0.6% | 445,535 B | 250.00 | 13.8 MiB (13.8) | 0.7 MiB |
| join | large | tinox | 240.4 µs (238.4 µs–243.3 µs) | 235.6 µs–251.3 µs | 1.5% | 394,966 B | 250.00 | 13.9 MiB (14.0) | 1.8 MiB |
| utf8 | small | boehm | 5.5 µs (5.4 µs–5.7 µs) | 5.2 µs–5.9 µs | 2.1% | 8,512 B | 20.61 | 8.8 MiB (8.9) | 0.6 MiB |
| utf8 | small | tinox | 3.8 µs (3.8 µs–3.9 µs) | 3.8 µs–3.9 µs | 1.2% | 4,911 B | 4.67 | 8.7 MiB (8.9) | 2.0 MiB |
| utf8 | large | boehm | 2.41 ms (2.34 ms–2.47 ms) | 2.20 ms–2.56 ms | 2.0% | 3,840,314 B | 1,000.00 | 17.1 MiB (17.2) | 0.5 MiB |
| utf8 | large | tinox | 2.73 ms (2.70 ms–2.74 ms) | 2.45 ms–3.03 ms | 0.4% | 2,197,314 B | 800.00 | 29.3 MiB (30.8) | 14.9 MiB |

The variance columns:

- IQR and min–max are taken over all 25 timed rounds per cell.
- CV is the spread between the 5 process medians.

Every cell varies by less than 5% between processes.

## Correctness findings

The oracle found two output bugs. Both are fixed, and the measurements above include the fixes.

- **Bug 526 (#896)** — `Json::serialize` and `Json::stringify` wrote U+0001–U+001F (other than `\t\n\r`) raw.
  The output was invalid JSON that strict parsers reject. Tinox's own lenient parser had hidden it.
- **Bug 527 (#898)** — JSON floats were written with `%g`, which keeps 6 significant digits: `48059.14` became
  `48059.1` and `123456789.123` became `1.23457e+08`. They are now written in the shortest form that round-trips.

One related problem remains open:

- **Bug 528 (#900)** — NaN and ±Infinity are written as bare `nan`/`inf`. This needs a design decision.

After the fixes, every check agrees: 36 validation runs (6 operations × empty, small and large input × 2
collectors) plus all 120 timed processes.

## Measured bottlenecks

1. **The Tinox collector retained discarded parse trees (Bug 529, #901, fixed).**
   - The first baseline (`f7780fcd`) showed `parse large` with a median peak RSS of 737 MiB (max 909 MiB) under
     the Tinox collector, against 22.7 MiB with Boehm, growing without bound with run time.
   - Root cause: the marker kept slab slot i − 1 alive for every reference to slot i, to allow a one-past-end
     pointer, and did so inside traced slabs too. Dead neighbours then chained garbage across generations.
   - After the fix the tree is reclaimed: `parse large` 121 MiB, `deserialize large` 87 MiB, `parse small`
     9 MiB (was 66 MiB).
   - Collections rise from 15 to 309 per 1000 operations, which costs 8–10% time on the large parse cases.
   - The Tinox peak is still 4–5× Boehm's. In a 30 s run it levels off at about 240 MiB: memory of the
     large-object path (glibc) that is not returned, not retained objects.
2. **Repeated `+` on a growing string is quadratic.**
   - `concat large` allocates 940 MB per operation to produce a 119 KB report: every `s = s + …` copies the whole
     prefix.
   - It takes 136 ms (Boehm) and 186 ms (Tinox; 438 ms before the Bug 529 fix). Tinox spends 63% of
     instructions in marking and scanning (`local_scan`, `mark_drain`, `span_mark`) and 29% in memset/memcpy.
   - Building the same text with `join` takes 0.20 ms and 0.24 ms, 680× and 770× faster.
   - For small inputs the difference is about 2×.
3. **Float formatting dominates serialization.**
   - In `serialize large` (Tinox), `printf_fp`, `hack_digit` and `__mpn_divrem` are 32% and `strtod` another
     5% of instructions; the string escaper `jsonBuilderAddString` is 8%.
   - The round-trip float formatting from Bug 527 tries `%.15g` and parses it back with `strtod`, and retries with
     up to 17 digits.
4. **UTF-8 traversal validates the same text twice and allocates per character.**
   - In `utf8 large` (Tinox), `tinoxUtf8Invalid` and `tinox_unicode_require_valid` each cost 7.1%: both
     `Unicode::codePointCount` and `Unicode::codePoints` validate first.
   - `chars()` allocates one string per scalar, which makes allocation the largest single cost
     (`local_allocate_small` 26.9%). The operation allocates 2.2 MB (Tinox) and 3.8 MB (Boehm) per pass over
     157 KB of text.
5. **Collector differences.**
   - Tinox is faster on small inputs: 1.2 µs against 2.8 µs (serialize), 0.83 µs against 1.2 µs (deserialize),
     0.93 µs against 1.3 µs (parse), 0.22 µs against 0.62 µs (concat).
   - On large inputs Tinox is faster only for serialize (2.08 ms against 2.27 ms). Boehm wins elsewhere:
     1.90 ms against 2.54 ms (deserialize), 2.05 ms against 3.00 ms (parse), 2.41 ms against 2.73 ms (utf8),
     0.20 ms against 0.24 ms (join), 136 ms against 186 ms (concat).
   - Tinox allocates 11–43% fewer bytes per operation, except `concat large`, where both copy the same bytes.
   - The two collectors count allocation differently (see `benchmarks/allocation_elimination`), so the byte
     counts are comparable only within a collector.

## Optimization proposals (not implemented)

- Return memory of the large-object path, or move mid-sized objects to slabs, to close the remaining 4–5×
  peak-RSS gap to Boehm on large parse trees.
- Concat: either document `join`/a builder for loops, or let the compiler turn `s = s + …` on a local that is
  not aliased into an append on an over-allocated buffer.
- Serialization: replace the `%.Ng`+`strtod` loop with a shortest-round-trip algorithm (Ryu or Grisu-style).
  Output stays byte-identical, so `json_float_precision` keeps guarding it.
- UTF-8: validate once per call chain, or cache validity on the string; give `codePoints` a non-allocating
  counting path.

`results.json` and `profiles/` are the baseline any of these changes should be compared against with
`benchmarks/protocol` (#819).
