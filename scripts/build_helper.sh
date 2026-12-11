#!/usr/bin/env bash
# Build helper/rtlv-slang into target/rtlv-slang/rtlv-slang (ADR-0010).
# RTLV_SLANG_BUILD: slang build directory (read only). cargo build never needs this.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SLANG_BUILD="${RTLV_SLANG_BUILD:?set RTLV_SLANG_BUILD to a slang build directory (see README)}"
OUT="$ROOT/target/rtlv-slang"

command -v cmake >/dev/null || { echo "build_helper: cmake not found" >&2; exit 2; }
# slang's build tree uses GNUInstallDirs: `lib`, or `lib64` on RHEL/Fedora/openSUSE
lib=""
for d in lib lib64; do
  if [ -f "$SLANG_BUILD/$d/libsvlang.a" ]; then lib="$d"; break; fi
done
[ -n "$lib" ] || {
  echo "build_helper: libsvlang.a not found in $SLANG_BUILD/lib or $SLANG_BUILD/lib64 (set RTLV_SLANG_BUILD)" >&2; exit 2; }
SLANG_BUILD="$(cd "$SLANG_BUILD" && pwd)"

gen=()
if [ ! -f "$OUT/CMakeCache.txt" ] && command -v ninja >/dev/null; then gen=(-G Ninja); fi
cmake -S "$ROOT/helper/rtlv-slang" -B "$OUT" "${gen[@]}" -DRTLV_SLANG_BUILD="$SLANG_BUILD"
cmake --build "$OUT" --parallel
"$OUT/rtlv-slang" --version
echo "built $OUT/rtlv-slang"
