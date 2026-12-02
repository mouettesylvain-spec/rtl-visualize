#!/usr/bin/env bash
# Bench smoke + budget gate (docs/07-testing.md). Release builds.
#  1. `budgets` bench: measures key workloads, exits non-zero if a doc 00 / task budget is exceeded.
#  2. `criterion` bench in `--test` mode: runs every criterion bench once (no statistics).
# Frontend benches need slang (RTLV_SLANG) and python3; they are skipped with a message otherwise.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo bench -p rtlv-bench --bench budgets
cargo bench -p rtlv-bench --bench criterion -- --test
echo "bench_smoke: OK"
