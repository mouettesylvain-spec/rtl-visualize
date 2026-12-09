#!/usr/bin/env bash
# Validate fixtures with slang. Good fixtures: 0 errors. errors/: every file must fail.
# Each fixture README has a line "**Top:** `name`" and optionally "**Extra slang flags:** `...`".
# UVM fixtures (dir `uvm_*`, or flags mentioning $RTLV_UVM_HOME): `$RTLV_UVM_HOME` in the flags is
# expanded; skipped with a message when RTLV_UVM_HOME is unset (README + expected.md still required).
set -u
SLANG="${RTLV_SLANG:-/mnt/d/visualizer/slang/build/bin/slang}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FX="$ROOT/tests/fixtures"
if [ ! -x "$SLANG" ]; then echo "slang not found at $SLANG (set RTLV_SLANG)" >&2; exit 2; fi
UVM_HOME="${RTLV_UVM_HOME:-}"
fail=0; pass=0; skip=0
ok()  { echo "PASS $1"; pass=$((pass+1)); }
skp() { echo "SKIP $1: $2"; skip=$((skip+1)); }
bad() { echo "FAIL $1: $2" >&2; fail=$((fail+1)); }

# hier.sv (legacy single-file fixture)
if "$SLANG" --top top "$FX/hier.sv" >/dev/null 2>&1; then ok hier.sv; else bad hier.sv "slang errors"; fi

for dir in "$FX"/*/; do
  name="$(basename "$dir")"
  [ -f "$dir/README.md" ] || { bad "$name" "missing README.md"; continue; }
  [ -f "$dir/expected.md" ] || bad "$name" "missing expected.md"
  if [ "$name" = errors ]; then
    for f in "$dir"/*.sv; do
      if "$SLANG" "$f" >/dev/null 2>&1; then bad "errors/$(basename "$f")" "expected slang to fail"
      else ok "errors/$(basename "$f") (fails as intended)"; fi
    done
    continue
  fi
  top="$(sed -n 's/^\*\*Top:\*\* `\([A-Za-z0-9_]*\)`.*/\1/p' "$dir/README.md" | head -1)"
  flags="$(sed -n 's/.*\*\*Extra slang flags:\*\* `\([^`]*\)`.*/\1/p' "$dir/README.md" | head -1)"
  [ -n "$top" ] || { bad "$name" "no **Top:** in README"; continue; }
  case "$name" in uvm_*) uvm=1 ;; *) uvm=0 ;; esac
  case "$flags" in *'$RTLV_UVM_HOME'*|*'${RTLV_UVM_HOME}'*) uvm=1 ;; esac
  if [ $uvm -eq 1 ]; then
    if [ -z "$UVM_HOME" ]; then skp "$name" "UVM fixture, RTLV_UVM_HOME not set"; continue; fi
    if [ ! -f "$UVM_HOME/src/uvm_pkg.sv" ]; then bad "$name" "no src/uvm_pkg.sv under RTLV_UVM_HOME=$UVM_HOME"; continue; fi
    flags="${flags//\$\{RTLV_UVM_HOME\}/$UVM_HOME}"; flags="${flags//\$RTLV_UVM_HOME/$UVM_HOME}"
  fi
  # shellcheck disable=SC2086
  out="$("$SLANG" --top "$top" $flags "$dir"/*.sv 2>&1)"; rc=$?
  if [ $rc -eq 0 ] && echo "$out" | grep -q "Build succeeded: 0 errors"; then ok "$name (top $top$([ $uvm -eq 1 ] && echo ', UVM'))"
  else bad "$name" "slang rc=$rc"; echo "$out" | tail -5 >&2; fi
done

# synthetic generator: 100 and 10000 instances
GEN="$ROOT/scripts/gen_synthetic.py"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
for n in 100 10000; do
  d="$TMP/syn$n"
  if python3 "$GEN" "$n" $((n*4)) --out "$d" >/dev/null && \
     "$SLANG" --top syn_top "$d"/*.sv >/dev/null 2>&1; then ok "synthetic $n instances"
  else bad "synthetic $n" "generation or slang failed"; fi
done

echo "passed=$pass skipped=$skip failed=$fail"
[ $fail -eq 0 ]
