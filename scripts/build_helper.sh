#!/usr/bin/env bash
# Build helper/rtlv-slang into target/rtlv-slang/rtlv-slang (ADR-0010).
# RTLV_SLANG_BUILD: slang build directory (read only). cargo build never needs this.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SLANG_BUILD="${RTLV_SLANG_BUILD:-/mnt/d/visualizer/slang/build}"
OUT="$ROOT/target/rtlv-slang"

command -v cmake >/dev/null || { echo "build_helper: cmake not found" >&2; exit 2; }
[ -f "$SLANG_BUILD/lib/libsvlang.a" ] || {
  echo "build_helper: $SLANG_BUILD/lib/libsvlang.a not found (set RTLV_SLANG_BUILD)" >&2; exit 2; }
SLANG_BUILD="$(cd "$SLANG_BUILD" && pwd)"

gen=()
if [ ! -f "$OUT/CMakeCache.txt" ] && command -v ninja >/dev/null; then gen=(-G Ninja); fi
cmake -S "$ROOT/helper/rtlv-slang" -B "$OUT" "${gen[@]}" -DRTLV_SLANG_BUILD="$SLANG_BUILD"
cmake --build "$OUT" --parallel
"$OUT/rtlv-slang" --version
echo "built $OUT/rtlv-slang"
