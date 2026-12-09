#!/usr/bin/env bash
# Open the ibex UVM testbench (dv/uvm/core_ibex) in the viewer.
#   scripts/view_ibex_uvm.sh [IBEX_DIR] [rtlv-app options, e.g. --uvm-test core_ibex_base_test]
# IBEX_DIR defaults to $RTLV_IBEX_REPO, then ~/rtl-designs/ibex. The checkout is only read:
# the filtered filelist and the cache go to ${XDG_CACHE_HOME:-~/.cache}/rtlv/ibex-uvm.
# Needs slang ($RTLV_SLANG) and UVM 1.2 ($RTLV_UVM_HOME, default ~/uvm-1.2).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IBEX="${RTLV_IBEX_REPO:-$HOME/rtl-designs/ibex}"
if [ $# -gt 0 ] && [ "${1#-}" = "$1" ]; then IBEX="$1"; shift; fi
IBEX="$(cd "$IBEX" && pwd)"
D="$IBEX/dv/uvm/core_ibex"
[ -f "$D/ibex_dv.f" ] || { echo "no ibex UVM testbench at $D" >&2; exit 2; }
export RTLV_UVM_HOME="${RTLV_UVM_HOME:-$HOME/uvm-1.2}"
[ -f "$RTLV_UVM_HOME/src/uvm_pkg.sv" ] || { echo "UVM 1.2 not found: set RTLV_UVM_HOME" >&2; exit 2; }
export PRJ_DIR="$IBEX" LOWRISC_IP_DIR="$IBEX/vendor/lowrisc_ip"
W="${XDG_CACHE_HOME:-$HOME/.cache}/rtlv/ibex-uvm"
mkdir -p "$W"
# The C file and the functional-coverage interfaces (non-standard covergroups) are left out.
grep -v 'date\.c\|/fcov/core_ibex_fcov\|/fcov/core_ibex_pmp_fcov' "$D/ibex_dv.f" > "$W/ibex_dv.f"
# Defines that ibex's scripts/compile_tb.py passes to the simulator.
cat > "$W/extra.f" <<'EOF'
+define+DM_ADDR=1A11_0000
+define+DM_ADDR_MASK=0000_0FFF
+define+BOOT_ADDR=8000_0000
+define+DEBUG_MODE_HALT_ADDR=8000_0000
+define+DEBUG_MODE_EXCEPTION_ADDR=8000_0008
+define+UVM_REGEX_NO_DPI
+define+DV_FCOV_DISABLE
-Wno-string-int-concat
EOF
APP="$ROOT/target/release/rtlv-app"
[ -x "$APP" ] || cargo build --release -q -p rtlv-app --manifest-path "$ROOT/Cargo.toml"
exec "$APP" --sv -f "$D/ibex_dv_defines.f" -f "$W/extra.f" -f "$W/ibex_dv.f" \
  --top core_ibex_tb_top --cache "$W/cache" --project "$W" "$@"
