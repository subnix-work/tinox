# Performance regression protocol (#819)

This is the one result format and the one comparison rule used for compiler, application and runtime
benchmarks. A comparison answers **pass**, **fail** or **inconclusive**, and only pass qualifies a candidate.
`protocol.py` implements it, and `protocol_test.py` (part of `make check`) pins the rule.

## What a result records (versioned)

| Item | Where |
|---|---|
| Protocol version | `protocol`. Every file is checked, and a mismatch is refused. |
| Inputs | `workloads.json` holds each kernel's path and expected checksum. `input_sha256` hashes each kernel's sources (it hashes the service sources plus load settings for ingested runs). Comparing different inputs **fails**. |
| Toolchain | `meta.toolchain`: tinox version, binary sha256, clang, libgc, build mode. |
| Hardware | `meta.hardware`: CPU model, logical cores, frequency governor, kernel. |
| Affinity | `meta.affinity`: the `taskset` CPU list, or `unpinned`. |
| Warm-up and samples | `settings.warmup` and `settings.samples` (9 by default). The order is randomized per round with a recorded seed. |
| Timing kind | Each metric is labelled `in-process` (the kernel's own clock around the work, excluding startup) or `end-to-end` (process wall time measured by the harness, or request latency from the independent load client). |
| Raw samples | Every sample is kept. That includes failed ones, which carry an `error` (non-zero exit, missing output, wrong checksum, request errors). Nothing is dropped or averaged away. |

## Rule

1. Calibrate on **at least 3 repeated baseline runs** before judging any candidate (`calibrate`).
   - The threshold for each metric is `max(3%, 3 × (max − min) / median of the run medians)`.
   - The noise limit is `2 × the worst within-run IQR/median`.
   - The rule text is stored in the thresholds file.
2. Compare a candidate against a baseline run made with the same inputs (`compare`). The first matching row decides:

   | Condition | Verdict |
   |---|---|
   | Any failed sample in either run (wrong checksum, crash, errors), or differing inputs | **fail** (exit 1) |
   | Median above `1 + threshold` **and** the candidate's first quartile above the baseline's third quartile | **fail** |
   | Within-run noise above `max(noise limit, threshold)`; a median above the threshold while the quartile ranges overlap; fewer than 5 valid samples; or a workload not measured | **inconclusive** (exit 2) |
   | Otherwise | **pass** (exit 0) |

   A noisy or incomplete measurement therefore can never pass silently.

Thresholds are only valid for the machine and toolchain they were calibrated on, which is recorded in the file.
Recalibrate on a new machine, or when the baseline toolchain changes.

## Workloads

| Name | Kind | Measures |
|---|---|---|
| `fib` | kernel | Recursive static calls, `fib(41)` (checksum 165580141) |
| `sieve` | kernel | `List<Bool>` indexed reads and writes: 50 sieves below 1,000,000 (checksum 3,924,900 = 50 × 78,498 primes) |
| `service_small` | service | End-to-end `GET /small` through `benchmarks/service_latency`. Each `run_bench.py` file is one sample of its steady-phase p50, p99 and 1/throughput, and request errors make it a failed sample. Percentiles come from raw per-request latencies, not histogram buckets (the bucket-edge bug #506 does not apply). |

The kernels accept two test hooks, used only to verify the protocol itself:

- `BENCH_SLOWDOWN=k` repeats the work k more times with the same checksum. The repeated call's argument comes
  from an opaque runtime call, because LLVM otherwise merges repeated pure calls and the "slowdown" disappears.
  That happened in the first version.
- `BENCH_CORRUPT=1` reports a wrong checksum.

## Usage

```sh
cargo build --release
P=benchmarks/protocol/protocol.py
for i in 1 2 3 4 5; do python3 $P run --label baseline$i --cpus 2 --out base$i.json; done
python3 $P calibrate --out thresholds.json base*.json
# rebuild the candidate compiler, then:
python3 $P run --label candidate --cpus 2 --out cand.json
python3 $P compare --thresholds thresholds.json base1.json cand.json   # exit 0 / 1 / 2

# service: one run_bench file per sample, the same settings for every file
python3 benchmarks/service_latency/run_bench.py --profile small --conns 32 --duration 10 --warmup 3 --cold 1 \
    --cpus 0-3 --client-cpus 8-15 --out s1.json   # x5
python3 $P ingest --workload service_small --label svc1 --input-sha256 <hash of service sources + flags> \
    --out svc1.json s1.json s2.json s3.json s4.json s5.json
```

## Checked-in calibration (2026-12-17)

These runs were made on an AMD Ryzen 9 9950X3D (32 logical cores, `powersave` governor), Linux 7.3.8, with
tinox 2.9.11 (develop 2dec9106), clang 23.1.7 and gc 8.2.12. The kernels were pinned to CPU 2; the service ran
on CPUs 0–3 and the client on 8–15.

- `results/baseline{1..5}.json`: 5 kernel runs × 9 samples (2 warm-up).
- `results/service/baseline{1..3}.json`: 3 service runs × 5 samples of 10 s each. The raw per-request latency
  files (~4M entries each) are not checked in.

| Metric | Threshold | Noise limit | Baseline run medians |
|---|---|---|---|
| fib in-process ms | 3.0% | 1.5% | 264–265 |
| fib end-to-end ms | 3.0% | 1.4% | 265.4–266.3 |
| sieve in-process ms | 9.6% | 8.9% | 219–226 |
| sieve end-to-end ms | 9.6% | 8.1% | 220.5–227.5 |
| service p50 ms | 3.9% | 2.5% | 0.078–0.079 |
| service p99 ms | 3.0% | 18.7% | — |
| service 1/throughput | 3.0% | 3.7% | ~400k req/s |

What these thresholds mean:

- `sieve` is allocation-bound (a fresh 1M-element list per round). One of its five baseline runs was 3% slower
  throughout, so its threshold is wider, and a sieve regression below ~10% is not detectable on this machine.
- The service p50 is reported with 1 µs resolution, close to 1.3% of the value.
- p99 is noisy between samples, so p99 changes count only when the quartile ranges separate.

Verified on this machine:

- an unchanged candidate passes;
- `BENCH_SLOWDOWN=1` (2×) fails every kernel metric;
- `BENCH_CORRUPT=1` fails on the checksum;
- comparing two service baselines passes.

## Limitations

- The in-process clock (`now()`) has millisecond resolution, which is why the kernels run ~250 ms.
- No frequency pinning is attempted (the governor is recorded, not changed), and turbo or thermal state can
  move the medians. That variability is what calibration measures.
- No collector comparison yet: #820 adds per-collector allocation metrics on top of this format.
