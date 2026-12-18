# GC stress workloads (Tinox GC vs Boehm)

`run.py` builds `Main.tnx` once per collector (`TINOX_GC=tinox|boehm`), runs each workload in fresh
processes with alternating order, checks that both collectors produce the same checksum and reports
medians of wall time, CPU seconds, peak RSS, collection count and the mutator stalls seen per batch
(inclusive log2 histogram intervals).

```sh
python3 benchmarks/gc_stress/run.py --runs 3 --scale 0.25 --cpus 0-15 --out /tmp/gc_stress.json
```

Workloads: `churn` (short-lived small objects), `trees` (binary-trees), `liveheap-2M` (2M live
objects plus churn), `mapchurn`, `bigblocks` (large pointer-free strings), `fragment` (mixed sizes,
random survival), `threads-N` (the churn workload on N threads, total work constant).
`results.json` holds the raw samples of the run described in the issue.

## Reading the latency data (#762)

New JSON files carry `"latency": "ceil-us-log2-interval-v2"`. Each nonnegative batch
duration is rounded up to whole microseconds before bucketing. The zero bucket holds only
zero. Positive buckets cover [1, 1], [2, 3], [4, 7], [8, 15], etc. The last bucket starts
at 2^39 µs and includes all larger observations. The observed `lat_max_us` caps every upper
bound, including the last one.

For p50, p99 and p999 (99.9%), `lat_p*_lo_us` and `lat_p*_hi_us` bracket the nearest-rank
quantile of those rounded observations. For example, 15 µs alone produces [8, 15].
The table reports the median of each endpoint across runs. A ratio of point estimates
cannot be inferred from these intervals. With `lat_samples=0` the program omits latency
fields. This includes threaded workloads whose worker-local histograms are not merged.

The three historical result files below predate this change. Their `lat_p*_us` fields
encode **lower** edges for positive buckets after truncating nanoseconds to whole µs.
A value of 8 means [8, 15] in that representation. A value of 1 could represent 0 or 1 µs
or even an empty histogram. The final bucket has no fixed upper bound. Do not compare
these fields directly with the new intervals. The wall times and maxima in those files
were measured independently of the quantile calculation.

## Results

`results-before-723.json` (global heap lock) and `results.json` (thread-owned spans, #723): three
runs per workload on a 32-thread Ryzen 9 9950X3D, workload pinned to CPUs 0-15, medians. Wall time
for the constant-total-work churn workload (Tinox / Boehm):

| Threads | Before | After |
|---:|---:|---:|
| 1 | 1.14 s / 1.00 s | 0.68 s / 0.99 s |
| 2 | 4.0 s / 0.63 s | 0.57 s / 0.65 s |
| 4 | 5.2 s / 0.41 s | 0.65 s / 0.57 s |
| 8 | 9.5 s / 0.65 s | 0.61 s / 0.68 s |
| 16 | 17.9 s / 0.88 s | 0.57 s / 1.14 s |

## Parallel marking (#726)

A collection spent 330-510 ms marking the 2M-object live heap (about 9M objects, ~55 ns each, one
cache miss per object) and only ~40 ms sweeping. Three changes, measured on the same machine
(`results-after-726.json`, full scale, three runs, CPUs 0-15):

- The mark loop prefetches: popped objects wait in a 16-entry ring, and the slot metadata of an
  object's children is fetched before they are looked up.
- The span index had 1024 buckets and chains of ~6 descriptors for a 370 MiB heap; it has 32768.
  Together with the prefetching this halves a single-threaded mark (500 -> 255 ms).
- Heaps of 8 MiB and more are marked by up to 4 threads (`TINOX_GC_MARKERS=N` overrides, 1 = mark
  alone; more than 4 gave no further gain on this machine). The helpers are created before the world
  is stopped, because a parked mutator may hold a libc lock that `pthread_create` needs. Mark bits
  are set atomically, work is shared through the collector's mark stack in chunks, and big
  conservative ranges are split so every participant gets a share.

| liveheap-2M | Before | After | Boehm |
|---|---:|---:|---:|
| wall | 2772 ms | 1521 ms | 1317 ms |
| max stall | 523 ms | 166 ms | 149 ms |
| peak RSS | 667 MiB | 583 MiB | 479 MiB |

The threshold started at 32 MiB; lowering it to 8 MiB (same run settings) takes `trees` from 289 to 201 ms
wall and from 6.7 to 2.8 ms max stall (Boehm 1.5 ms) and changes nothing else. `fragment` spends about
10 ms per collection (5 ms mark, 4 ms freeing large blocks); its 20 ms max stall also contains mutator
work and heap growth.

## Peak RSS (span pool, one malloc arena)

With 16 threads the peak RSS was 84-108 MiB (Boehm 23). The 64 KiB slabs came from `aligned_alloc`,
so they lived in the allocating thread's malloc arena, and every thread's first `calloc` (slab
descriptors, large blocks) created an arena that cost a 2 MiB huge page (THP=always). Slabs now come
from a pool of `mmap`ed 1 MiB chunks (idle slabs beyond 64 give their pages back), and the collector
sets `M_ARENA_MAX=1` unless `MALLOC_ARENA_MAX` is set, since its own metadata is allocated under the
heap lock anyway. 16 threads: 23-25 MiB; `liveheap-2M` 667 -> 525 MiB (Boehm 480).

Known gaps: `fragment`'s max stall is about 2x Boehm's, and `liveheap-2M`'s is still about 4x on this
run (163 vs 38 ms; Boehm's varies between 37 and 150 ms from run to run).

## Memory limits, live heaps and fragmentation (#797)

```sh
python3 benchmarks/gc_stress/run.py --suite memory --mem-limit none 1G 512M --runs 5 \
    --out results-797.json --baseline benchmarks/gc_stress/baseline-797.json
python3 benchmarks/gc_stress/run.py --report results-797.json --baseline benchmarks/gc_stress/baseline-797.json
```

The `memory` suite runs four workloads:
- `shuffled`: 500k long-lived subtrees referenced in a Fisher-Yates-shuffled order, with a random 1/64 replaced per round. Neighbouring slots point to unrelated addresses.
- `churn`: high churn.
- `fragment`: mixed sizes with random survival.
- `liveheap-2M`.

**Seeds:** each seeded workload has a fixed default seed. `--seed N` (`SEED=N`) replaces it. Every run compares the checksums of both collectors, and a mismatch fails both runs.

**Memory limits:** `--mem-limit 512M` runs the program in a transient systemd user scope (`MemoryMax`, `MemorySwapMax=0`). This is the cgroup v2 `memory.max` mechanism `docker --memory` uses. The program reads `memory.max` from its own cgroup (`cg_memory_max`). A run whose limit did not apply fails.

**Failed runs stay in the JSON:** this covers timeouts, OOM kills (SIGKILL; the kernel log shows `CONSTRAINT_MEMCG`), checksum mismatches and limit mismatches. Each failed run keeps its `error` and kernel rusage, and the table reports a `failed runs` row. Medians use only successful runs.

### Source of each metric

| Field | Meaning | Source |
|---|---|---|
| `rss_mib` | peak RSS of the process | kernel, `wait4` rusage `ru_maxrss` (run.py) |
| `cpu_s` | user + system CPU, all threads | kernel, `wait4` rusage (run.py) |
| `rss_post_kib`, `rss_hwm_kib` | RSS after a forced collection at the end of the workload, while the live set is still referenced; peak RSS so far | kernel, `/proc/self/status` `VmRSS`/`VmHWM` (program) |
| `live_bytes` | bytes in objects kept by that forced collection | collector, `Debug::gcLiveBytes()`. Tinox GC: requested sizes, recorded by the collection. Boehm: its rounded object sizes over all marked objects (`GC_enumerate_reachable_objects_inner`). The two differ per object; compare each collector with itself. |
| `used_estimate_bytes`, `heap_bytes` | heap minus free blocks plus allocation since the last collection; reserved heap | collector, `gcStat` 5 and 0 |
| `alloc_bytes`, `alloc_mib_per_s` | bytes allocated during the workload; that divided by its wall time | collector, `gcStat` 3 (same size convention as `live_bytes`) |
| `collections` | collections during the workload | collector, `gcStat` 4 |
| `pause_*` | per-collection pause histogram: p50/p99/p999 intervals and maximum in µs, the same buckets as `lat_*` | collector, timed by itself (`gcStat` 6-8, 100-140). Tinox GC: the whole collection including the sweep. Boehm: `GC_EVENT_START`..`GC_EVENT_END`; Boehm sweeps lazily afterwards, during allocation. |
| `lat_*`, `wall_ms` | mutator stalls per batch, wall time | program, `tinox_clock_nanos` |

Collections, allocation and pauses are read before the forced collection, so they cover the workload only.

### Results

`results-797.json`: 5 runs per configuration on a Ryzen 9 9950X3D with CPUs 0-15 at the default seeds. Medians over successful runs; "worst" is the largest per-run maximum.

| Configuration | Collector | Runs ok | Wall ms | Peak RSS MiB | RSS after GC MiB | Live MiB | Alloc MiB/s | Collections | p50 pause µs | p99 pause µs | Max pause µs (median / worst) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|---|---:|
| shuffled | tinox | 5/5 | 537 | 570 | 571 | 213.7 | 684 | 10 | [1024, 2047] | [32768, 39761] | 39761 / 46213 |
| shuffled | boehm | 5/5 | 457 | 451 | 452 | 308.2 | 1196 | 14 | [512, 1023] | [32768, 37002] | 37002 / 56385 |
| shuffled@1G | tinox | 5/5 | 535 | 570 | 571 | 213.7 | 687 | 10 | [1024, 2047] | [32768, 41852] | 41852 / 46930 |
| shuffled@1G | boehm | 5/5 | 460 | 480 | 481 | 308.2 | 1188 | 13 | [512, 1023] | [32768, 37820] | 37820 / 41146 |
| shuffled@512M | tinox | **0/5** | OOM-killed at 516 MiB | | | | | | | | |
| shuffled@512M | boehm | 5/5 | 457 | 450 | 452 | 308.2 | 1196 | 13 | [512, 1023] | [32768, 33925] | 33925 / 54566 |
| churn | tinox | 5/5 | 2722 | 14 | 9 | 0.3 | 2066 | 5563 | [64, 127] | [128, 255] | 267 / 313 |
| churn | boehm | 5/5 | 3909 | 14 | 9 | 0.4 | 2108 | 11705 | [64, 127] | [128, 255] | 2926 / 3475 |
| churn@512M | tinox | 5/5 | 2733 | 14 | 9 | 0.3 | 2057 | 5563 | [64, 127] | [128, 255] | 267 / 400 |
| churn@512M | boehm | 5/5 | 3990 | 14 | 9 | 0.4 | 2065 | 11704 | [64, 127] | [128, 255] | 2645 / 2935 |
| fragment | tinox | 5/5 | 956 | 437 | 438 | 206.2 | 4315 | 33 | [8192, 16383] | [16384, 23916] | 23916 / 30169 |
| fragment | boehm | 5/5 | 814 | 508 | 509 | 206.9 | 5187 | 47 | [4096, 8191] | [8192, 10786] | 10786 / 24055 |
| fragment@512M | tinox | 5/5 | 959 | 438 | 438 | 206.2 | 4301 | 33 | [8192, 16383] | [16384, 24017] | 24017 / 24396 |
| fragment@512M | boehm | 5/5 | 818 | 508 | 510 | 206.9 | 5162 | 47 | [4096, 8191] | [8192, 15517] | 15517 / 24284 |
| liveheap-2M | tinox | 5/5 | 1885 | 639 | 640 | 185.7 | 604 | 13 | [8192, 16383] | [131072, 171357] | 171357 / 181640 |
| liveheap-2M | boehm | 5/5 | 1504 | 479 | 480 | 260.1 | 1117 | 21 | [4096, 8191] | [131072, 155934] | 155934 / 161340 |
| liveheap-2M@512M | tinox | **0/5** | OOM-killed at 516 MiB | | | | | | | | |
| liveheap-2M@512M | boehm | 5/5 | 1492 | 479 | 480 | 260.1 | 1126 | 21 | [4096, 8191] | [131072, 156309] | 156309 / 165575 |

`churn@1G` and `fragment@1G` match their unlimited rows; they are in the JSON. The ratios follow, and the slowdowns in the first bullet are over Boehm:

- **Tinox GC peak RSS per live byte:** `shuffled` 2.7, `liveheap-2M` 3.4, `fragment` 2.1. The Tinox GC has no notion of the container limit. With about 200 MiB live it is OOM-killed under 512 MiB, where Boehm fits: [Bug 549 (#952)](https://github.com/subnix-work/tinox/issues/952). For `fragment` it needs 14% less RSS than Boehm. `churn` is 30% faster than Boehm with a tenth of its maximum pause, while `shuffled`/`liveheap-2M` are 18-25% slower.
- **RSS after a forced collection equals the peak** for both collectors in every configuration: freed pages stay mapped.
- **Maximum pauses:** the Tinox GC's varies by about 10% between runs. Boehm's is bimodal between identical runs, independent of the limit: `fragment` 9-31 ms, `liveheap-2M` 41-170 ms.

### Baseline and growth flags

`baseline-797.json` holds the medians and worst runs of `results-797.json`. `--baseline` flags a median that is above both the baseline median × (1 + `--growth`, default 0.25) and the worst baseline run. The run then exits with status 1, unless the baseline's `explained` map names that key.

Boehm's bimodal maximum pause is the only explained key. A repeat of the full suite against the baseline produced no other flag. `--write-baseline` refuses fewer than 5 runs or a scaled run. Unit tests: `tests/gc_stress_run_test.py`.
