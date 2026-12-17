# Test coverage evidence

This is a record of which suites ran and which checks they omitted. It does
not measure source line coverage. Run the aggregate check from the checkout
root with cargo-nextest installed.

```sh
python3 scripts/check_coverage.py --lane local --policy workspace --nextest -- make check
python3 -m json.tool "$(ls -t target/coverage/local-*.json | head -1)"
```

The check workflow uploads only the JSON summaries. Artifact names include
the job, GitHub run ID and attempt. Every invocation also creates a unique
file, so even two runs of the same lane in one attempt stay separate. Check
the first failure before interpreting a successful rerun. Raw nextest XML
and command logs can contain application output and stay outside the upload.

## Reading a report

- `executed` counts test invocations by suite. Dogfood counts as one aggregate.
  An invoked test may fail or omit some work, so use the other fields too.
- `failed` names failed cases or the command when no case was reported.
  `command_status` preserves the runner result, including zero when a
  successful command lost required coverage. It is null for a missing tool
  detected before execution. `errors` lists the gate failures.
- `ignored` records harness exclusions. `internally_skipped` records explicit
  omissions with reasons and the applicable exception, if any. One test can
  emit several omissions. Never subtract marker counts from invocations.
- `tools` contains reported tool versions. Null means missing or no usable
  version output. `result` is passed, passed_with_omissions, omitted or failed.

## Policy and test authorship

Required is the default. A missing executable declared via `--require`, an
ignored test or a skip marker fails the job. The optional policy reports
omissions but still fails real command errors and empty test runs. Try both
policies with a deliberately absent tool. The first command must exit 1.

```sh
python3 scripts/check_coverage.py --lane probe --require tinox-missing-fixture -- make workspace-ext
python3 scripts/check_coverage.py --lane probe --policy optional --require tinox-missing-fixture -- make workspace-ext
```

Only the aggregate workspace policy permits the manual LSP timing benchmark,
the opt-in AI compiler checks, Docker source builds and h2spec covered by
dedicated jobs, a mismatched Unicode reference version, and HTTP/3 cases
requiring special native libraries or curl support. Dedicated image and
protocol jobs have no workspace exceptions. Missing database clients, brokers,
debugger tools and ordinary HTTP clients must fail required coverage.

Emit `eprintln!("SKIP: reason")` before any prerequisite-based early return,
including partial coverage. A silent return is indistinguishable from success.
For cargo jobs use `scripts/check-no-skips.sh` or libtest with `--show-output`.
The aggregate uses the coverage profile's JUnit output and nextest status
lines for ignored cases. The XML run ID must match. A stale report, a missing
nextest installation or a test format change that hides ignored cases fails
the aggregate. Run verbose Python unittest suites when skips are possible.
An interrupted runner or failed setup before the wrapper starts may leave
no summary. Check the job log in that case.
