# Collector stress during thread creation and native calls (#799)

`crates/tinox/tests/gc_thread_stress.rs` runs `tests/fixtures/gc_thread_stress` (`Main.tnx` plus the
native `stress.c`) 40 times per collector, Tinox and Boehm. It runs in `make check` and natively on
the ARM64 lane of `check.yml`, which keeps `results.json` as an artifact.

## What a run does

A run's sizes come from its seed:

- **Attach churn.** Foreign C threads are created, attach (nested), build a chain of Tinox heap
  blocks reachable only from their stack while allocating garbage, detach and exit. Each round is
  verified. The task that started them is blocked in `pthread_join` meanwhile.
- **Blocked native calls.** Tasks block in a native call (on a condition variable) until the main
  thread opens a gate. Each holds its borrowed `String` argument and a chain it allocated itself.
  Both must be unchanged after waves of forced collections.
- **Task creation and exit.** In waves, tasks are spawned, allocate and return a value. Every
  value is checked, and every wave ends with a forced collection.
- **Live payload.** The main thread keeps 2,000 strings live for the whole run and checks them at
  the end.

## What fails a run

A run fails when any of the following happens:

- it hits the 20 s timeout or exits non-zero;
- a value is lost or corrupted;
- no collection happens beyond the forced ones;
- the thread count does not return to its baseline (incomplete teardown).

Each run records its seed, elapsed time and thread counts (baseline, peak, final) in
`target/qualification/gc-thread-stress/results.json`.

To replay a run, use its seed:

```sh
TINOX_STRESS_SEED=<seed> TINOX_STRESS_RUNS=1 cargo test --release -p tinox --test gc_thread_stress
```

As a negative check, removing `tinox_thread_attach`/`detach` from the churn threads makes every run
fail: the Tinox collector exits with 125, and Boehm aborts with 134.

## Published run

The run below is on x86-64, with base seed 101836724 and seeds base to base + 39 for each
collector. The ARM64 results come from the CI artifact.

| Collector | Passed | Median ms | Max ms | Baseline threads | Peak threads | Teardown complete |
| --- | --- | --- | --- | --- | --- | --- |
| tinox | 40/40 | 8 | 20 | 1 | 17 | 40/40 |
| boehm | 40/40 | 18 | 39 | 16 | 52 | 40/40 |

Boehm's baseline includes its parallel marker threads.
