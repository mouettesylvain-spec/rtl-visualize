# rtlv_uvm_dump.sv: UVM topology dump for rtl-visualize

`rtlv_uvm_dump.sv` writes the component tree of a simulated UVM 1.2 run as `rtlv-uvm-topology` v1 JSON
(format: `docs/decisions/ADR-0013-uvm-testbench-view.md`). Load the file in rtl-visualize with `--uvm-topology FILE`.
The testbench view then marks what the run really built: confirmed, static only, run-time only, or a different class.

## How it hooks in (no testbench edits)
The file has a package `rtlv_uvm_dump_pkg` and a module `rtlv_uvm_dump`. Nothing instantiates the module, so the
simulator elaborates it as a **second top** next to your testbench top. Its `initial` block reads `+RTLV_UVM_DUMP=FILE`.
Without the plusarg it returns at once and does nothing. With the plusarg it waits until the common domain's
`end_of_elaboration` phase has ended (`uvm_phase::wait_for_state`). At that point build and connect are complete,
and UVM forbids creating components after it. It then walks `uvm_root` and writes FILE (`$fopen`/`$fwrite`):
- every component (port proxies excluded): `get_full_name()` and `get_type_name()`;
- every port, export and imp, through its `uvm_port_component_base` proxy (a child component of the owner). For each
  one it writes the full name, the type name (`uvm_analysis_port`, `uvm_seq_item_pull_imp`, ...), the role from
  `is_port/is_export/is_imp`, and `get_connected_to` full names;
- `test` (the type name of `uvm_test_top`, or `+UVM_TESTNAME` if there is no `uvm_test_top`), and `uvm_version`
  (`uvm_revision_string()`, e.g. `UVM-1.2`).

Entries are sorted by path through associative arrays keyed by full name. Strings are JSON-escaped.
Only the UVM 1.2 API is used: no DPI, no macros, no simulator-specific code.

Why a module: a package that no design unit imports is not elaborated by every simulator (Questa drops it), so its
code would never run. The module is the hook and needs no edit to your files.

**Compile order:** put `rtlv_uvm_dump.sv` anywhere after `uvm_pkg` (it imports `uvm_pkg`). It does not depend on
your files.
**Tops:** VCS, Xcelium and Verilator elaborate every uninstantiated module as a top when you give no top option.
Questa `vsim`/`vopt` take the tops on the command line, so you **must add `rtlv_uvm_dump`** there. With any
simulator, if you pass an explicit top list (`-top`, `vopt ... tops`), add `rtlv_uvm_dump` to it.

## Command lines (`TB` = your testbench files, `tb_top` = your top)
- **Questa**: `vlog -sv +incdir+$UVM_HOME/src $UVM_HOME/src/uvm_pkg.sv rtlv_uvm_dump.sv TB`, then
  `vsim -c tb_top rtlv_uvm_dump +UVM_TESTNAME=base_test +RTLV_UVM_DUMP=topology.json -do "run -all; quit"`.
  Keep whatever you already use for UVM DPI (`-sv_lib`, or `+define+UVM_NO_DPI`). With Questa's precompiled UVM,
  compile this file with the same `-L` as your testbench. With `vopt`, write `vopt tb_top rtlv_uvm_dump -o opt`.
  With `qrun`, add `-top rtlv_uvm_dump` if you pass `-top`.
- **VCS**: `vcs -sverilog -ntb_opts uvm-1.2 rtlv_uvm_dump.sv TB` (if you use `-top tb_top`, add
  `-top rtlv_uvm_dump`), then `./simv +UVM_TESTNAME=base_test +RTLV_UVM_DUMP=topology.json`.
- **Xcelium**: `xrun -uvm -uvmhome CDNS-1.2 rtlv_uvm_dump.sv TB +UVM_TESTNAME=base_test +RTLV_UVM_DUMP=topology.json`
  (if you use `-top tb_top`, add `-top rtlv_uvm_dump`).
- **Verilator** (not working, see below): `verilator --binary --timing -DUVM_NO_DPI -Wno-MULTITOP +incdir+$UVM_HOME/src
  $UVM_HOME/src/uvm_pkg.sv rtlv_uvm_dump.sv TB` with no `--top-module` (it takes only one top), then
  `obj_dir/V<first top> +UVM_TESTNAME=base_test +RTLV_UVM_DUMP=topology.json`.

Verilator 5.020 cannot build stock Accellera UVM 1.2 with this command. Its preprocessor fails on
`` `UVM_VERSION_STRING `` (an unterminated `` `" `` that cascades into every file). With that macro patched in a scratch
copy, 7 parse errors remain inside UVM: `uvm_callback.svh:201/204`, `uvm_component.svh:3616`,
`uvm_tr_database.svh:368` (`type_id` not found), and 3 cases of unsupported `randomize() with` in
`uvm_sequence_builtin.svh`. None of the errors are in `rtlv_uvm_dump.sv`. A newer Verilator with a Verilator-adapted
UVM may work, but this is untested.

## What the dump contains besides `print_topology`
The dump lists every component. `print_topology` hides some of them, so expect a few extra entries.
- The UVM-internal fifos of each sequencer, `req_fifo` and `sqr_rsp_analysis_fifo` (type `uvm_tlm_fifo #(T)`,
  `print_enabled = 0`), and their `put_export`, `get_peek_export`, `put_ap`, `get_ap` and `analysis_export`.
- The built-in ports: driver `seq_item_port` and `rsp_port`, sequencer `seq_item_export` and `rsp_export`
  (connected to `sqr_rsp_analysis_fifo.analysis_export`).

## Checking
`scripts/uvm_dump_check.sh [dump.json ...]` compiles the package with `tests/fixtures/uvm_apb` in slang (needs
`RTLV_UVM_HOME`). It also validates the committed `topology_*.json` and any dumps you pass, for example one from a
Questa or VCS run.

The fixture dumps `tests/fixtures/uvm_apb/topology_{base_test,override_test}.json` are **hand-written**: no simulator
here can run UVM. They follow the fixture README trees plus the UVM 1.2 internals listed above.
`topology_mismatch.json` is the `base_test` run changed in 3 ways:
- `slave_1` is passive, so its `drv`, `sqr` and the `seq_item` connection are missing;
- an extra `env.cov` (`apb_coverage`) with `master.mon.ap -> env.cov.analysis_export`;
- `env.sb` has class `apb_strict_scoreboard` instead of `apb_scoreboard`.
