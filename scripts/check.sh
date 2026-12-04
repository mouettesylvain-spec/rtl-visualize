#!/usr/bin/env bash
# CI gate: fmt, clippy -D warnings, tests.
#   --helper  also build helper/rtlv-slang (needs cmake, a C++ compiler and a slang build),
#             compare it with stock slang and fail the parity tests if it is missing.
#   --bench   additionally run scripts/bench_smoke.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
bench=0
helper=0
for a in "$@"; do
  case "$a" in
    --bench) bench=1 ;;
    --helper) helper=1 ;;
    *) echo "usage: check.sh [--helper] [--bench]" >&2; exit 2 ;;
  esac
done
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
if [ "$helper" = 1 ]; then
  scripts/build_helper.sh
  python3 -I helper/test/compare.py --helper "$PWD/target/rtlv-slang/rtlv-slang"
  export RTLV_REQUIRE_HELPER=1
fi
cargo test --workspace
if [ "$bench" = 1 ]; then
  scripts/bench_smoke.sh
fi
