#!/usr/bin/env bash
# T31 spike: run slang (and the rtlv-slang helper if built) on tests/fixtures/uvm_apb with UVM 1.2.
# Reports wall time, peak RSS and JSON size with/without UVM and with scope options.
# Needs RTLV_UVM_HOME (dir containing src/uvm_pkg.sv); skips with a message otherwise.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SLANG="${RTLV_SLANG:-/mnt/d/visualizer/slang/build/bin/slang}"
HELPER="$ROOT/target/rtlv-slang/rtlv-slang"
FX="$ROOT/tests/fixtures/uvm_apb"
if [ -z "${RTLV_UVM_HOME:-}" ] || [ ! -f "$RTLV_UVM_HOME/src/uvm_pkg.sv" ]; then
  echo "SKIP uvm_spike: set RTLV_UVM_HOME to a UVM 1.2 tree (needs src/uvm_pkg.sv)"; exit 0
fi
[ -x "$SLANG" ] || { echo "slang not found at $SLANG (set RTLV_SLANG)" >&2; exit 2; }
U="$RTLV_UVM_HOME/src"
OUT="$(mktemp -d)"; trap 'rm -rf "$OUT"' EXIT
SRC=(+incdir+"$U" "$U/uvm_pkg.sv" "$FX/apb_if.sv" "$FX/apb_slave.sv" "$FX/apb_pkg.sv" "$FX/tb_top.sv")

# 1. compile check: zero errors
log="$("$SLANG" --top tb_top "${SRC[@]}" 2>&1)"; rc=$?
echo "$log" | grep -E "Build (succeeded|failed)"
if [ $rc -ne 0 ] || ! echo "$log" | grep -q "Build succeeded: 0 errors"; then echo "FAIL: fixture does not compile"; echo "$log" | tail -20; exit 1; fi

measure() { # name, command...
  local name=$1; shift
  /usr/bin/time -f "%e %M" -o "$OUT/$name.time" "$@" >/dev/null 2>"$OUT/$name.err"
  local rc=$?; read -r w m <"$OUT/$name.time"
  local sz; sz=$(stat -c %s "$OUT/$name.json" 2>/dev/null || echo 0)
  printf "%-34s rc=%d wall=%6ss rss=%7s KB json=%11s B\n" "$name" "$rc" "$w" "$m" "$sz"
}

# baseline without UVM: interface + DUT + tiny wrapper (no testbench)
cat >"$OUT/base_wrap.sv" <<'EOS'
module base_wrap; logic c=0, r=0; apb_if bus(.pclk(c),.presetn(r)); apb_slave dut(.bus(bus)); endmodule
EOS
measure baseline_no_uvm "$SLANG" --top base_wrap "$FX/apb_if.sv" "$FX/apb_slave.sv" "$OUT/base_wrap.sv" --ast-json "$OUT/baseline_no_uvm.json" --ast-json-source-info
measure stock_full "$SLANG" --top tb_top "${SRC[@]}" --ast-json "$OUT/stock_full.json" --ast-json-source-info
# stock --ast-json-scope only resolves root-level names (instances); packages do not resolve (empty output)
measure stock_scope_tb_top "$SLANG" --top tb_top "${SRC[@]}" --ast-json "$OUT/stock_scope_tb_top.json" --ast-json-source-info --ast-json-scope tb_top
measure stock_scope_apb_pkg "$SLANG" --top tb_top "${SRC[@]}" --ast-json "$OUT/stock_scope_apb_pkg.json" --ast-json-source-info --ast-json-scope apb_pkg
if [ -x "$HELPER" ]; then
  measure helper_full "$HELPER" --top tb_top "${SRC[@]}" --ast-json "$OUT/helper_full.json" --ast-json-source-info
  measure helper_scope_tb_top "$HELPER" --top tb_top "${SRC[@]}" --ast-json "$OUT/helper_scope_tb_top.json" --ast-json-source-info --ast-json-scope tb_top
else
  echo "helper not built ($HELPER); skipping helper rows (scripts/build_helper.sh)"
fi

# 2. facts check on the full JSON: user package classes, bases, create calls, config_db calls
python3 -I - "$OUT/stock_full.json" <<'EOP' || { echo "FAIL: facts check"; exit 1; }
import json, sys
d = json.load(open(sys.argv[1]))
pk = {m['name']: m for cu in d['design']['members'] if cu['kind'] == 'CompilationUnit'
      for m in cu.get('members', []) if m['kind'] == 'Package'}
ap = pk['apb_pkg']
cls = {c['name']: c for c in ap['members'] if c['kind'] == 'ClassType'}
exp = ['apb_item','apb_seq','apb_sequencer','apb_driver','apb_err_driver','apb_monitor','apb_agent','apb_scoreboard','apb_env','base_test','override_test']
assert list(cls) == exp, list(cls)
bases = {n: c['baseClass'].split(' ', 1)[1] for n, c in cls.items()}
assert bases['override_test'] == 'base_test' and bases['apb_err_driver'] == 'apb_driver', bases
assert bases['apb_driver'].startswith('uvm_driver#('), bases
n = 0
def walk(x):
    global n
    if isinstance(x, dict):
        if x.get('kind') == 'StringLiteral' and x.get('literal') in ('master', 'snoop', 'sb', 'slave_%0d'): n += 1
        for v in x.values(): walk(v)
    elif isinstance(x, list):
        for v in x: walk(v)
walk([m for m in cls['apb_env']['members'] if m.get('name') == 'build_phase'])
assert n >= 4, n
uvm_size = len(json.dumps(pk['uvm_pkg']))
print(f"facts OK: {len(cls)} user classes, env.build_phase literals={n}, uvm_pkg json={uvm_size} B (compact) vs apb_pkg={len(json.dumps(ap))} B")
EOP
echo "uvm_spike OK"
