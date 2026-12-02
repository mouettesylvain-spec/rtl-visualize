#!/usr/bin/env bash
# CI gate: fmt, clippy -D warnings, tests. `--bench` additionally runs scripts/bench_smoke.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
bench=0
for a in "$@"; do
  case "$a" in
    --bench) bench=1 ;;
    *) echo "usage: check.sh [--bench]" >&2; exit 2 ;;
  esac
done
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
if [ "$bench" = 1 ]; then
  scripts/bench_smoke.sh
fi
