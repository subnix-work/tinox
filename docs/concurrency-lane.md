# Concurrency qualification lane (#802)

`scripts/concurrency_lane.py` runs the timing-sensitive fixtures listed in
`scripts/concurrency_lane.json` many times each. They are the existing `tests/e2e` cases for
scheduled work, collector export, cancellation and service shutdown.

```sh
python3 scripts/concurrency_lane.py run --tinox target/release/tinox                  # 40 runs each
python3 scripts/concurrency_lane.py run --tinox target/release/tinox --select task_scopes --runs 5
python3 scripts/concurrency_lane.py run --tinox target/release/tinox --seed 802        # replay an order
```

## Guarantees

- **Builds and order.** Each fixture is built once, then run `runs` times (default 40) with a bounded
  deadline (`run_timeout_s`, 30 s). Runs of all fixtures are interleaved in an order derived from
  `--seed`, and the seed is recorded so a failure can be replayed.
- **Ports.** The fixtures bind OS-assigned ports themselves (`httpServerCreate(0)`); the lane passes
  none.
- **Process groups.** Every run gets its own process group, and on a timeout the whole group is
  killed. A process that outlives its run fails the run with "process group survived the run",
  whether it is still in the group afterwards or keeps the output open after the program exited.
  The group is then killed.
- **Records.** `results.json` records the commit (and whether the tree was dirty), compiler, seed,
  resource settings (CPU count, affinity, load average, `RLIMIT_NOFILE`/`RLIMIT_NPROC`, `TINOX_*`
  environment) and, for each run, fixture, index, attempt, outcome, exit code, duration and errors.
  The output of a failed run is kept in `diagnostics/`.
- **Retries.** `--retries N` re-runs a failed run up to N times. Retries are separate entries
  (`attempt` > 0, counted as `retried_passes`), and the verdict is computed from the initial runs
  only: a retry can never turn a failure into a pass.
- **Injected failure.** `--inject-failure NAME` expects an impossible extra output line from that
  fixture. The lane then fails and keeps the diagnostics, which proves the failure path.
  `tests/concurrency_lane_test.py` covers the failure path, retries, timeouts and surviving children
  with a fake compiler.
- **CI.** The `concurrency-lane` job in `.github/workflows/deep-checks.yml` runs the lane weekly and
  on demand with `--retries 1` and keeps `results.json` and the diagnostics as an artifact.

## Published run

The full run below used seed 802 on commit `e16156c8c3e2` of `develop`, with the
lane's own scripts not yet committed. The runtime and compiler match the merge of this lane. There
were 40 initial runs per fixture, 520 runs in total and no retries needed, on
32 CPUs (affinity 32) with a load average of 5.2 at
the start. Verdict: **pass**.

| Fixture | Category | Passed | Retried passes | Median ms | Max ms |
| --- | --- | --- | --- | --- | --- |
| `cron_semantics` | scheduled work | 40/40 | 0 | 2.5 | 3.5 |
| `scheduled_job_schedule` | scheduled work | 40/40 | 0 | 157.6 | 166.1 |
| `gc_telemetry` | collector export | 40/40 | 0 | 1.5 | 2.9 |
| `telemetry_json` | collector export | 40/40 | 0 | 1.0 | 2.0 |
| `task_cancel_watchdog` | cancellation | 40/40 | 0 | 5008.1 | 5011.4 |
| `task_await_cycle` | cancellation | 40/40 | 0 | 1.0 | 2.1 |
| `task_scopes` | cancellation | 40/40 | 0 | 1.1 | 1.7 |
| `task_cleanup` | cancellation | 40/40 | 0 | 11.1 | 12.2 |
| `task_shutdown` | service shutdown | 40/40 | 0 | 11.1 | 12.6 |
| `task_shutdown_watchdog` | service shutdown | 40/40 | 0 | 5008.5 | 5010.8 |
| `task_service_watchdog` | service shutdown | 40/40 | 0 | 5001.4 | 5001.8 |
| `service_hooks` | service shutdown | 40/40 | 0 | 31.8 | 32.8 |
| `service_stop_failure` | service shutdown | 40/40 | 0 | 1.2 | 2.7 |

The three watchdog fixtures take 5 s each by design: they wait for the cancellation watchdog. A
full run therefore takes about 11 minutes.
