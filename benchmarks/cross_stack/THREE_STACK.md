# Tinox, Go and Rust under the same contract (#823)

[`three-stack/`](three-stack/metrics.csv) is one complete run of the unchanged #707 harness with the Rust fixture added. It uses the same schedule, the same arrival rates, the same 1,024-key snapshot, the same CPU/memory limits and the same load client, and gates every stack on the same contract first. It ran on December 17, 2026 from develop 6f792f9b with rustc 1.100.1, Go 1.27.5 and Tinox 2.9.11, on the same host as the [two-stack results](RESULTS.md).

**Read [the fixture differences](README.md#rust-fixture-823-and-how-it-differs) before the numbers.** Two short repetitions per point cannot establish capacity ratios. The host ran unrelated containers during the run, and affinity does not reserve CPUs.

Reproduce:

```sh
python3 run.py --out local-three   # all three stacks
python3 report.py local-three --write
```

## Sweep

This table uses the same rule as RESULTS.md: the highest offered rate that passed p99 ≤ 20 ms and ≤ 0.1% unsuccessful slots in both repetitions.

| Workload | Stack | Passing offered rate | Mean achieved rate | Worse p99 (ms) | First level that missed |
| --- | --- | ---: | ---: | ---: | ---: |
| JSON | Tinox | 200,000 | 199,682 | 19.564 | none tested above |
| JSON | Go | 64,000 | 63,995 | 0.997 | 200,000 |
| JSON | Rust | 200,000 | 199,934 | 4.119 | none tested above |
| CRUD | Tinox | 2,400 | 2,400 | 6.740 | 8,000 |
| CRUD | Go | 2,400 | 2,400 | 6.261 | 8,000 |
| CRUD | Rust | 1,200 | 1,199 | 4.391 | 2,400 |
| Mixed | Tinox | 3,000 | 3,000 | 6.423 | 12,000 |
| Mixed | Go | 3,000 | 3,000 | 13.709 | 12,000 |
| Mixed | Rust | 3,000 | 3,000 | 4.957 | 12,000 |

Notes on the failures:

- **CRUD at 2,400/s:** Rust returned every response correctly, but its p99 was 42.6 and 33.4 ms in the two repetitions, while its p50 (3.3–3.5 ms) matched the other stacks. The tail cause (pool wait order, connection scheduling) was not isolated.
- **CRUD at 8,000/s:** all three stacks lost 68–71% of slots. The losses were queue expiry plus the follow-on 404 and wrong-value outcomes described in the README, and this ceiling is shared.
- **Mixed at 12,000/s:** Go and Rust answered everything (p99 74.6–160.7 ms). Tinox expired 0.16% and 4.36% of slots, with p99 up to 252.9 ms.

## Sustained phase and resource costs

These figures are per 20 s phase: mean app CPU seconds, and the worse p99, RSS and cgroup memory of the two repetitions. Every sustained phase was error-free.

| Workload | Stack | Offered/s | p99 (ms) | App CPU s | RSS (MiB) | cgroup (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| JSON | Tinox | 2,000 | 1.093 | 0.195 | 36.4 | 29.3 |
| JSON | Go | 2,000 | 1.100 | 0.402 | 16.9 | 10.9 |
| JSON | Rust | 2,000 | 1.092 | 0.199 | 4.7 | 5.0 |
| CRUD | Tinox | 400 | 8.680 | 0.142 | 23.8 | 18.4 |
| CRUD | Go | 400 | 9.099 | 0.290 | 18.3 | 12.1 |
| CRUD | Rust | 400 | 4.195 | 0.115 | 5.2 | 4.5 |
| Mixed | Tinox | 500 | 3.692 | 0.172 | 21.0 | 14.6 |
| Mixed | Go | 500 | 7.366 | 0.359 | 18.3 | 12.4 |
| Mixed | Rust | 500 | 3.598 | 0.141 | 5.1 | 4.3 |

Readiness from `docker run` to the first valid response, over six starts each:

| Stack | Readiness range |
| --- | --- |
| Tinox | 185–237 ms |
| Go | 160–173 ms |
| Rust | 162–171 ms |

Executable and image sizes:

| Stack | Executable bytes | Image bytes |
| --- | ---: | ---: |
| Tinox | 541,928 | 15,871,620 (dynamic glibc, libraries copied) |
| Go | 10,920,096 | 10,920,157 (static) |
| Rust | 1,449,752 | 5,378,940 (dynamic glibc, libraries copied) |

## What this supports

On this host and these inputs:

- At low load, Tinox uses about as much CPU per request as Rust and about half as much as Go.
- Its resident memory is the highest of the three, 4–7× Rust's.
- The JSON tail at 200,000 requests/s is much wider than Rust's (19.6 vs 4.1 ms p99).

The runs do not support a ranking of languages or code generation: HTTP stacks, threading models and database drivers differ as listed in the README. #756 and #707 remain the place to interpret latency budgets.
