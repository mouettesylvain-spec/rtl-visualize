#!/usr/bin/env bash
# Adversarial live-editing scenarios (crates/rtlv-bench/tests/live_scenarios.rs), with the
# slang helper and with stock slang.
#   scripts/live_scenarios.sh [--mnt DIR]   DIR: writable directory under /mnt for the polled case
#   --ignored                              also run the reproductions of open defects (they fail)
set -euo pipefail
cd "$(dirname "$0")/.."
extra=()
while [ $# -gt 0 ]; do
  case "$1" in
    --mnt) export RTLV_T28_MNT="$2"; shift 2 ;;
    --ignored) extra=(--include-ignored); shift ;;
    *) echo "usage: live_scenarios.sh [--mnt DIR] [--ignored]" >&2; exit 2 ;;
  esac
done
scripts/build_helper.sh
status=0
echo "== helper"
RTLV_REQUIRE_HELPER=1 cargo test -p rtlv-bench --test live_scenarios -- "${extra[@]}" || status=1
echo "== stock slang"
RTLV_SLANG_HELPER=off cargo test -p rtlv-bench --test live_scenarios -- "${extra[@]}" || status=1
exit $status
