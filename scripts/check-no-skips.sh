#!/usr/bin/env bash
# Required cargo lane. --show-output includes SKIP markers from passing
# tests and keeps the case name attached even for output on stderr.
set -euo pipefail
exec python3 "$(dirname "$0")/check_coverage.py" --lane "${COVERAGE_LANE:-cargo}" \
  -- cargo test "$@" -- --show-output --test-threads=1
