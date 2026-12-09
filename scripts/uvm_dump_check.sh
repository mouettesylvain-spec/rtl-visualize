#!/usr/bin/env bash
# T36: checks the UVM topology dump package and the committed rtlv-uvm-topology v1 files (ADR-0013).
#  1. slang compiles uvm_pkg + uvm/rtlv_uvm_dump.sv + tests/fixtures/uvm_apb with 0 errors, with explicit
#     tops and with auto-detected tops (rtlv_uvm_dump must come out as a second top). Needs RTLV_UVM_HOME.
#  2. validates tests/fixtures/uvm_apb/topology_*.json (and any JSON files given as arguments, e.g. a
#     dump from a real Questa/VCS run) against the format; stdlib python only, runs without UVM too.
# Usage: scripts/uvm_dump_check.sh [extra_dump.json ...]
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SLANG="${RTLV_SLANG:-/mnt/d/visualizer/slang/build/bin/slang}"
FX="$ROOT/tests/fixtures/uvm_apb"
PKG="$ROOT/uvm/rtlv_uvm_dump.sv"
fail=0

if [ -z "${RTLV_UVM_HOME:-}" ] || [ ! -f "$RTLV_UVM_HOME/src/uvm_pkg.sv" ]; then
  echo "SKIP uvm_dump_check slang compile: set RTLV_UVM_HOME to a UVM 1.2 tree (needs src/uvm_pkg.sv)"
else
  [ -x "$SLANG" ] || { echo "slang not found at $SLANG (set RTLV_SLANG)" >&2; exit 2; }
  U="$RTLV_UVM_HOME/src"
  SRC=(+incdir+"$U" "$U/uvm_pkg.sv" "$PKG" "$FX/apb_if.sv" "$FX/apb_slave.sv" "$FX/apb_pkg.sv" "$FX/tb_top.sv")
  for mode in explicit auto; do
    if [ $mode = explicit ]; then tops=(--top tb_top --top rtlv_uvm_dump); else tops=(); fi
    log="$("$SLANG" -Wno-empty-body "${tops[@]}" "${SRC[@]}" 2>&1)"; rc=$?
    if [ $rc -ne 0 ] || ! echo "$log" | grep -q "Build succeeded: 0 errors"; then
      echo "FAIL: slang ($mode tops) does not compile the package with uvm_apb"; echo "$log" | tail -20; fail=1
    elif ! echo "$log" | sed -n '/Top level design units:/,/^$/p' | grep -qx '    rtlv_uvm_dump'; then
      echo "FAIL: slang ($mode tops): rtlv_uvm_dump is not a top level unit"; echo "$log" | tail -8; fail=1
    else
      echo "slang ($mode tops): $(echo "$log" | grep -E 'Build succeeded')"
    fi
  done
fi

python3 -I - "$FX" "$@" <<'EOP' || fail=1
import copy, glob, json, os, sys

KEYS = {"format", "version", "test", "uvm_version", "components", "ports"}

def check(d):
    """Returns a list of format errors for a parsed rtlv-uvm-topology v1 document."""
    e = []
    if not isinstance(d, dict): return ["top level is not an object"]
    if set(d) != KEYS: e.append(f"keys {sorted(d)} != {sorted(KEYS)}")
    if d.get("format") != "rtlv-uvm-topology": e.append("format != rtlv-uvm-topology")
    if d.get("version") != 1 or isinstance(d.get("version"), bool): e.append("version != 1")
    for k in ("test", "uvm_version"):
        if not isinstance(d.get(k), str): e.append(f"{k} is not a string")
    comps, ports = d.get("components"), d.get("ports")
    if not isinstance(comps, list) or not isinstance(ports, list): return e + ["components/ports not lists"]
    cpaths, ppaths = [], []
    for c in comps:
        if not isinstance(c, dict) or set(c) != {"path", "type"} or not all(isinstance(c[k], str) for k in c):
            e.append(f"bad component {c!r}"); continue
        if not c["path"]: e.append("empty component path")
        cpaths.append(c["path"])
    for p in ports:
        if not isinstance(p, dict) or set(p) != {"path", "type", "role", "connected_to"}:
            e.append(f"bad port {p!r}"); continue
        if not (isinstance(p["path"], str) and isinstance(p["type"], str)): e.append(f"bad port strings {p!r}")
        if p["role"] not in ("port", "export", "imp"): e.append(f"bad role {p['role']!r} at {p['path']}")
        ct = p["connected_to"]
        if not isinstance(ct, list) or not all(isinstance(x, str) for x in ct):
            e.append(f"connected_to not a string list at {p['path']}"); continue
        if ct != sorted(set(ct)): e.append(f"connected_to not sorted/unique at {p['path']}")
        ppaths.append(p["path"])
    for name, lst in (("components", cpaths), ("ports", ppaths)):
        if lst != sorted(set(lst)): e.append(f"{name} paths not sorted/unique")
    cset, pset = set(cpaths), set(ppaths)
    if cset & pset: e.append(f"paths both component and port: {sorted(cset & pset)[:3]}")
    for path in cpaths:
        if "." in path and path.rsplit(".", 1)[0] not in cset: e.append(f"component {path}: parent missing")
    for p in ports:
        if not isinstance(p, dict) or not isinstance(p.get("path"), str): continue
        if p["path"].rsplit(".", 1)[0] not in cset: e.append(f"port {p['path']}: parent component missing")
        for t in p.get("connected_to") or []:
            if t not in pset: e.append(f"port {p['path']}: connected_to target {t} is not a port")
    return e

def load(path):
    with open(path, encoding="utf-8") as f: return json.load(f)

fx, extra = sys.argv[1], sys.argv[2:]
files = sorted(glob.glob(os.path.join(fx, "topology_*.json"))) + extra
names = {os.path.basename(f) for f in files}
bad = 0
for want in ("topology_base_test.json", "topology_override_test.json", "topology_mismatch.json"):
    if want not in names: print(f"FAIL: missing {want}"); bad = 1
docs = {}
for f in files:
    try: d = load(f)
    except (OSError, ValueError) as x: print(f"FAIL {f}: {x}"); bad = 1; continue
    errs = check(d)
    for x in errs[:10]: print(f"FAIL {f}: {x}")
    bad |= bool(errs); docs[os.path.basename(f)] = d
    if not errs: print(f"ok {os.path.relpath(f)}: {len(d['components'])} components, {len(d['ports'])} ports")

# validator self-test: each mutation of a valid doc must be rejected
base = docs.get("topology_base_test.json")
if base and not check(base):
    def m_unsorted(d): d["components"].reverse()
    def m_dangling(d): d["ports"][0]["connected_to"] = ["uvm_test_top.nowhere"]
    def m_role(d): d["ports"][0]["role"] = "provider"
    def m_key(d): d["extra"] = 1
    def m_type(d): d["components"][0]["type"] = 3
    def m_version(d): d["version"] = "1"
    for m in (m_unsorted, m_dangling, m_role, m_key, m_type, m_version):
        d = copy.deepcopy(base); m(d)
        if not check(d): print(f"FAIL: validator accepts mutation {m.__name__}"); bad = 1

# fixture semantics (uvm_apb README trees); UVM-internal sequencer fifos are excluded from the comparison
def user_tree(d):
    return {c["path"]: c["type"] for c in d["components"] if "_fifo" not in c["path"]}
def readme_tree(test, drv):
    t = {"uvm_test_top": test, "uvm_test_top.env": "apb_env", "uvm_test_top.env.sb": "apb_scoreboard"}
    for a in ("master", "slave_0", "slave_1", "snoop"):
        A = "uvm_test_top.env." + a
        t[A] = "apb_agent"; t[A + ".mon"] = "apb_monitor"
        if a != "snoop": t[A + ".drv"] = drv; t[A + ".sqr"] = "apb_sequencer"
    return t
def edges(d):
    return {(p["path"], t) for p in d["ports"] for t in p["connected_to"] if "_fifo" not in t}
E = "uvm_test_top.env."
want_edges = {(E + a + ".drv.seq_item_port", E + a + ".sqr.seq_item_export") for a in ("master", "slave_0", "slave_1")}
want_edges |= {(E + "master.mon.ap", E + "sb.item_imp"), (E + "snoop.mon.ap", E + "sb.item_imp")}
for f, test, drv in (("topology_base_test.json", "base_test", "apb_driver"),
                     ("topology_override_test.json", "override_test", "apb_err_driver")):
    d = docs.get(f)
    if not d or check(d): continue
    if d["test"] != test or user_tree(d) != readme_tree(test, drv) or edges(d) != want_edges:
        print(f"FAIL {f}: does not match the uvm_apb README tree/connections"); bad = 1
m = docs.get("topology_mismatch.json")
if m and base and not check(m) and not check(base):
    tb, tm = user_tree(base), user_tree(m)
    diff = {"missing": sorted(set(tb) - set(tm)), "extra": sorted(set(tm) - set(tb)),
            "class": sorted(p for p in set(tb) & set(tm) if tb[p] != tm[p])}
    if not (diff["missing"] and diff["extra"] and diff["class"]):
        print(f"FAIL topology_mismatch.json: needs missing+extra+differing class vs base_test, got {diff}"); bad = 1
sys.exit(1 if bad else 0)
EOP

if [ $fail -ne 0 ]; then echo "uvm_dump_check FAILED"; exit 1; fi
echo "uvm_dump_check OK"
