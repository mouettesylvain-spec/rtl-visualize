#!/usr/bin/env bash
# Open the CVA6 UVM testbench (verif/tb/uvmt, core-v-verif) in the viewer.
#   scripts/view_cva6_uvm.sh [CVA6_DIR] [rtlv-app options, e.g. --uvm-test NAME]
# CVA6_DIR defaults to $RTLV_CVA6_REPO, then ~/rtl-designs/cva6 (with verif/core-v-verif
# checked out). TARGET_CFG (default cv32a65x) picks the configuration. The checkout is only
# read: patched copies of verif/tb/uvmt and verif/env, and the cache go to ${XDG_CACHE_HOME:-~/.cache}/rtlv/cva6-uvm.
# slang is stricter than VCS: 13 errors remain in core-v-verif testbench classes, so the viewer
# shows a "partial" build (everything is elaborated; the errors are in class method bodies).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
R="${RTLV_CVA6_REPO:-$HOME/rtl-designs/cva6}"
if [ $# -gt 0 ] && [ "${1#-}" = "$1" ]; then R="$1"; shift; fi
R="$(cd "$R" && pwd)"
V="$R/verif/core-v-verif"
[ -d "$R/verif/tb/uvmt" ] && [ -d "$V/lib" ] || { echo "no CVA6 UVM testbench (with core-v-verif) at $R" >&2; exit 2; }
export RTLV_UVM_HOME="${RTLV_UVM_HOME:-$HOME/uvm-1.2}"
[ -f "$RTLV_UVM_HOME/src/uvm_pkg.sv" ] || { echo "UVM 1.2 not found: set RTLV_UVM_HOME" >&2; exit 2; }
TARGET_CFG="${TARGET_CFG:-cv32a65x}"
W="${XDG_CACHE_HOME:-$HOME/.cache}/rtlv/cva6-uvm"
U="$W/verif/tb/uvmt"
# Patched copy: slang rejects the token pasting in uvmt_cva6_macros.sv that VCS accepts.
# The copies are trees of symlinks: only the patched files are real copies, so opening any
# other source from the viewer edits the checkout.
rm -rf "$U" && mkdir -p "$W/verif/tb" && cp -rs "$R/verif/tb/uvmt" "$U"
patched() { rm "$1" && cp "$(readlink -f "$2")" "$1"; }
patched "$U/uvmt_cva6_macros.sv" "$R/verif/tb/uvmt/uvmt_cva6_macros.sv"
sed -i 's/``csr_name````idx``/``csr_name``idx``/g; s/``csr_name``\[``idx``\]/``csr_name``[idx]/g' "$U/uvmt_cva6_macros.sv"
ln -sfn "$R/verif/tests" "$W/verif/tests"
# Copy of verif/env (small): slang rejects the public sample() overrides of uvm_reg's protected
# sample() in the CSR register model (126 errors); VCS accepts them.
rm -rf "$W/verif/env" && cp -rs "$R/verif/env" "$W/verif/env"
patched "$W/verif/env/uvme/reg/cva6_csr_reg_file.sv" "$R/verif/env/uvme/reg/cva6_csr_reg_file.sv"
sed -i 's/^\( *\)virtual function void sample(uvm_reg_data_t data/\1protected virtual function void sample(uvm_reg_data_t data/' \
  "$W/verif/env/uvme/reg/cva6_csr_reg_file.sv"
printf -- '--compat vcs\n-Wno-index-oob\n-Wno-format-too-many-args\n--error-limit=0\n' > "$W/extra.f"
# Environment of flows/recipes/vcs_uvm_comp.py.
export CVA6_REPO_DIR="$R" TARGET="$TARGET_CFG" TARGET_CFG
export HPDCACHE_DIR="$R/core/cache_subsystem/hpdcache" SPIKE_PATH="$V/vendor/riscv/riscv-isa-sim"
export CVA6_UVMT_DIR="$U" CVA6_UVMT_PATH="$U" DV_UVMT_PATH="$U"
export CVA6_CORET_DIR="$R/verif/tb/core" CVA6_TB_DIR="$R/verif/tb/core"
export CVA6_UVME_PATH="$W/verif/env/uvme" DV_UVME_PATH="$W/verif/env/uvme"
export CV_CORE_LC=cva6 CV_CORE_UC=CVA6 TBSRC_HOME="$V/cva6/tb"
export CV_CORE_PKG="$V/core-v-cores/cva6" DESIGN_RTL_DIR="$V/core-v-cores/cva6/rtl"
L="$V/lib"
export DV_UVML_HRTBT_PATH="$L/uvm_libs/uvml_hrtbt" DV_UVML_TRN_PATH="$L/uvm_libs/uvml_trn"
export DV_UVML_MEM_PATH="$L/uvm_libs/uvml_mem" DV_UVML_LOGS_PATH="$L/uvm_libs/uvml_logs" DV_UVML_SB_PATH="$L/uvm_libs/uvml_sb"
export DV_UVMA_CORE_CNTRL_PATH="$L/uvm_agents/uvma_core_cntrl" DV_UVMA_RVFI_PATH="$L/uvm_agents/uvma_rvfi"
export DV_UVMA_ISACOV_PATH="$L/uvm_agents/uvma_isacov" DV_UVMA_CLKNRST_PATH="$L/uvm_agents/uvma_clknrst"
export DV_UVMA_AXI_PATH="$L/uvm_agents/uvma_axi5" DV_UVMA_CVXIF_PATH="$L/uvm_agents/uvma_cvxif"
export DV_UVMA_INTERRUPT_PATH="$W/verif/env/uvme/uvma_interrupt" DV_UVMA_DEBUG_PATH="$L/uvm_agents/uvma_debug"
export DV_UVMA_OBI_PATH="$L/uvm_agents/uvma_obi" DV_UVMA_OBI_MEMORY_PATH="$L/uvm_agents/uvma_obi_memory"
export DV_UVMC_RVFI_SCOREBOARD_PATH="$L/uvm_components/uvmc_rvfi_scoreboard"
export DV_UVMC_RVFI_REFERENCE_MODEL_PATH="$L/uvm_components/uvmc_rvfi_reference_model"
APP="$ROOT/target/release/rtlv-app"
[ -x "$APP" ] || cargo build --release -q -p rtlv-app --manifest-path "$ROOT/Cargo.toml"
exec "$APP" --sv -f "$W/extra.f" -I "$W/verif/env/uvme" -I "$U" \
  -D UVM -D HPDCACHE_ASSERT_OFF=1 -D SPIKE_TANDEM=0 \
  -f "$R/config/target/$TARGET_CFG/Flist.cva6" -f "$R/verif/tb/core/Flist.cva6_tb" -f "$U/uvmt_cva6.flist" \
  --top uvmt_cva6_tb --cache "$W/cache" --project "$W" "$@"
