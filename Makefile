# One entry point for everything (TESTPLAN Phase 0.1):
# Rule: no compiler commit without a green `make check`.
# `make install-hooks` activates the pre-push gate.

DOGFOOD_DIR ?= ../jgrep-tinox
export DOGFOOD_DIR

.PHONY: check test-and-dogfood test e2e dogfood install-hooks asan tsan checked clippy fuzz fuzz-replay grammar-sync workspace-ext

check: clippy test-and-dogfood grammar-sync workspace-stdlib docs-check ai-eval-test service-benchmark-test

# Runs `test` and `dogfood` concurrently (CI's `test` job runs this alone).
# The recursive make gives -j2 its own job server regardless of how `check`
# itself was invoked.
test-and-dogfood:
	$(MAKE) --output-sync=target -j2 test dogfood

# `test` and `dogfood` are independent (dogfood only needs the compiled
# tinox binary), so `check` runs them concurrently; clippy runs first and
# alone since it is quick and gates both. grammar-sync is a trivial cmp.

# Lint gate: 0 warnings across the whole workspace (bins + tests).
# Deliberate exceptions are #[allow(...)] with a justification in the code.
clippy:
	cargo clippy --release --workspace --all-targets -- -D warnings

# Rust unit tests (lexer, parser, typecheck, codegen, …) -- unrestricted
# `cargo test` also auto-discovers and runs every crates/tinox/tests/*.rs
# integration test binary, including e2e.rs/matrix.rs/boundary.rs/
# stdlib_smoke.rs below, so `check` does NOT also depend on `e2e` (found
# via `make check` itself taking measurably longer than it should: those
# four suites were running twice, once here and once via the `e2e` target
# -- an accidental side effect of e2e.rs originally being a standalone
# `bash tests/runtime_tests.sh` script with no overlap with `test`, then
# migrated to a plain cargo integration test without updating `check`'s
# dependency list -- not a deliberate flakiness-catching double-run).
#
# Runs under cargo-nextest when installed (every test in its own process,
# scheduled across all cores instead of one test binary after another;
# `cargo install cargo-nextest --locked`), falling back to plain
# `cargo test` otherwise. nextest does not run doctests, so those run
# separately in the nextest branch.
test:
	@if cargo nextest --version >/dev/null 2>&1; then \
		cargo nextest run --cargo-profile ci --workspace --no-fail-fast && \
		cargo test --profile ci --workspace --doc; \
	else \
		echo "cargo-nextest not installed -- falling back to cargo test (slower)"; \
		cargo test --profile ci; \
	fi

# End-to-end: golden tests (tests/e2e/*.tnx) + generated context matrix
# + boundary cases + stdlib smoke gate (use every tinox-core module once).
# Already covered by `test` above -- kept as its own target for quickly
# iterating on just these suites during development, not part of `check`.
e2e:
	cargo test --release -p tinox --test e2e --test matrix --test boundary --test stdlib_smoke

# Workspace-source lane (issue #313): consumes extended-tier modules straight
# from this checkout via [[overrides]] -- no registry, no install. Registry/
# artifact compatibility stays with stdlib_smoke et al., which resolve real
# installed packages. Already part of `test`; standalone for quick iteration.
workspace-ext:
	cargo test --release -p tinox --test local_override --test h2spec_conformance --test ws_conformance -- --show-output

# Dogfood: build examples/ + benchmarks/, build and test jgrep/ygrep
# (jgrep checkout configurable via DOGFOOD_DIR)
dogfood:
	cargo build --profile ci --workspace
	TINOX_BIN=$(CURDIR)/target/ci/tinox bash scripts/dogfood.sh

# Sanitizer run (TESTPLAN 2.3): e2e suite with the AddressSanitizer runtime.
# Plain malloc instead of Boehm-GC (-DTINOX_NO_GC), so ASan sees every
# allocation; leaks are deliberate here (detect_leaks=0), the target is
# overflows/UAF. Not part of `make check` — run weekly/before releases.
asan:
	cargo build --release
	TINOX_CFLAGS="-fsanitize=address -g -DTINOX_NO_GC" \
	ASAN_OPTIONS="detect_leaks=0" \
	cargo test --release -p tinox --test e2e --test boundary

# ThreadSanitizer run: the concurrency-focused suites (spawn/scope/cancellation, connection and
# task budgets, WebSocket accept loops, HTTP stress) against a runtime.c built with
# -fsanitize=thread. Plain malloc (-DTINOX_NO_GC): Boehm's stop-the-world signalling is not
# TSan-compatible. LIMITATION: only the C runtime is instrumented -- the LLVM code tinox
# generates is not, so this finds data races inside runtime.c (task registry, workers, limits,
# metrics), not races in user code or between user code and the runtime. Thread-leak reports are
# off (many tests deliberately leave a service task running at exit). The full e2e suite is not
# included: it is mostly single-threaded and takes ~26 min under TSan (gc_telemetry cannot pass
# without a GC). Reports are written to target/tsan-reports/ and the target fails if any exists
# (a test only fails on a race if it happens to check the program's exit code, so that alone is
# not enough). Not part of `make check`.
TSAN_TESTS = --test concurrency_budgets --test http_server_gc_stress_curl --test task_cancellation \
	--test task_scopes --test ws_concurrent_connections --test ws_annotations \
	--test metrics_with_routes_curl --test body_size_limit_curl
tsan:
	cargo build --release
	rm -rf target/tsan-reports && mkdir -p target/tsan-reports
	TINOX_CFLAGS="-fsanitize=thread -g -DTINOX_NO_GC" \
	TSAN_OPTIONS="report_thread_leaks=0 halt_on_error=0 log_path=$(CURDIR)/target/tsan-reports/rep" \
	cargo test --release --no-fail-fast -p tinox $(TSAN_TESTS)
	@if ls target/tsan-reports/rep.* >/dev/null 2>&1; then \
		echo "ThreadSanitizer reported races:"; grep -h SUMMARY target/tsan-reports/rep.* | sort | uniq -c; exit 1; \
	fi

# Checked run (TESTPLAN Phase 4): e2e + boundary suite with the
# heap-kind registry (-DTINOX_CHECKED, see `tinox build --checked`).
# Array/map runtime functions check their pointers — dispatch bugs
# abort loudly. Green = no false positives across the whole test set.
checked:
	cargo build --release
	TINOX_CFLAGS="-DTINOX_CHECKED" \
	cargo test --release -p tinox --test e2e --test boundary

# Fuzz campaign (issues #111, #817; see fuzz/README.md "Campaign runner"): fuzz/run.py builds
# every target listed in fuzz/targets.json, replays its seeds and reviewed regression cases, then
# fuzzes it for FUZZ_SECONDS (per target, not total) and writes an auditable report
# (FUZZ_REPORT). Every target gets one status: clean / resource-limit pass; crash, timeout,
# regression-failed, unexplained, did-not-terminate, not-executed and build-failed fail the
# campaign, so a mandatory target that never ran cannot pass as clean.
#
# History kept from the shell loop this replaces: every harness builds runtime.c with
# -DTINOX_NO_GC (nothing is freed), so long runs end in libFuzzer's rss limit (oom-* artifact,
# exit 71) and late slow-unit-* reports; neither is a finding. The runner restarts a process on
# the shared corpus after such a stop instead of using -fork, whose coordinator crashes in
# GlobalEnv::secondsSinceProcessStartUp under clang 23, and kills (did-not-terminate) a process
# that outlives its budget by 60 s. `make fuzz-replay` only builds and replays (no fuzzing).
FUZZ_SECONDS ?= 60
FUZZ_REPORT ?= fuzz/report.json
fuzz:
	cargo build --release -p tinox
	python3 fuzz/run.py --seconds $(FUZZ_SECONDS) --report $(FUZZ_REPORT)

fuzz-replay:
	cargo build --release -p tinox
	python3 fuzz/run.py --replay-only --report $(FUZZ_REPORT)

# Issue #267: editors/vscode/syntaxes/tinox.tmLanguage.json and
# editors/eclipse/tinox-eclipse/grammars/tinox.tmLanguage.json are
# deliberately maintained as byte-identical duplicates (CLAUDE.md) -- each
# editor ecosystem wants the grammar in its own conventional location, and
# there's no symlink/build step keeping the two in sync. This is what
# makes that convention self-enforcing instead of relying on remembering
# to update both by hand: docs.html/docs_en.html, the other pair
# maintained under the identical convention, silently drifted for weeks
# with nothing catching it.
grammar-sync:
	cmp editors/vscode/syntaxes/tinox.tmLanguage.json editors/eclipse/tinox-eclipse/grammars/tinox.tmLanguage.json

# Activate git hooks (pre-push runs `make check`)
install-hooks:
	git config core.hooksPath .githooks
	@echo "core.hooksPath = .githooks set (pre-push: make check)"

# Local evaluation protocol regressions: no model/provider calls.
.PHONY: ai-eval-test
ai-eval-test:
	python3 -m unittest discover -v -s benchmarks/ai -p '*_test.py'

# Current metadata/guide are reproducible; translated prose and version pages
# remain deliberate publications. Python 3.11+ supplies tomllib.
.PHONY: docs-generate docs-check docs-stage docs-release-check
docs-generate:
	cargo build --release -p tinox
	python3 scripts/reference.py generate

docs-check:
	cargo build --profile ci -p tinox
	python3 -m unittest discover -s tests -p '*_test.py'
	python3 scripts/reference.py check --tinox target/ci/tinox
	python3 scripts/website.py --tinox target/ci/tinox

docs-stage:
	cargo build --release -p tinox
	python3 scripts/reference.py stage

docs-release-check:
	python3 scripts/reference.py verify-release
	python3 scripts/release_manifest.py verify --strict

# Write docs/releases/<compiler>.json for the supported service stack (docs/supported-stack.md, #558).
.PHONY: release-manifest
release-manifest:
	python3 scripts/release_manifest.py generate

# Real-daemon acceptance of `tinox docker --source-build` (#309): needs docker and network, builds the
# builder image when missing. Not part of `check`.
.PHONY: docker-e2e
docker-e2e:
	TINOX_DOCKER_E2E=1 cargo test --release -p tinox --test docker_source_build -- --nocapture

# Exercise unpublished extended modules separately from registry/archive tests.
.PHONY: workspace-stdlib
workspace-stdlib:
	bash scripts/check-workspace-stdlib.sh

# Independent HTTP lifecycle regression for benchmark load accounting (#312).
.PHONY: service-benchmark-test
service-benchmark-test:
	python3 -m unittest discover -s benchmarks/service_latency -p '*_test.py'
	python3 -m unittest discover -s benchmarks/cross_stack -p '*_test.py'
	python3 -m unittest discover -s benchmarks/local_gc -p '*_test.py'
	python3 -m unittest discover -s benchmarks/protocol -p '*_test.py'
	python3 -m unittest discover -s benchmarks/json_string -p '*_test.py'
	python3 -m unittest discover -s fuzz -p 'run_test.py'

# Linux loopback probe with independent Python WebSocket clients (#710).
.PHONY: ui-sessions
ui-sessions:
	cargo build --profile ci -p tinox
	python3 benchmarks/ui_sessions/verify.py target/ci/tinox target/ui-sessions.json
