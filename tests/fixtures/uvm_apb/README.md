# uvm_apb (T31 spike fixture)
Small original UVM 1.2 testbench for an APB slave. Used by the UVM tests, `scripts/uvm_spike.sh` and `scripts/validate_fixtures.sh` (needs `RTLV_UVM_HOME`; skipped without it).
**Top:** `tb_top`
**Extra slang flags:** `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (UVM first; then `apb_if.sv apb_slave.sv apb_pkg.sv tb_top.sv`)

Files: `apb_if.sv` (interface), `apb_slave.sv` (DUT), `apb_pkg.sv` (all classes), `tb_top.sv` (clock/reset, DUT, `uvm_config_db#(virtual apb_if)::set`, `run_test()`).
Features covered: `uvm_sequence#(apb_item)`/`uvm_sequencer#(apb_item)`/`uvm_driver#(apb_item)` specializations, analysis port (monitor) and `uvm_analysis_imp` (scoreboard),
active/passive agent via `get_is_active()`, `type_id::create` with literal names and `$sformatf` in a `for` loop (N=2), `seq_item_port.connect`, `ap.connect(imp)`, type override.
Run with `+UVM_TESTNAME=base_test` or `override_test` (selects the test class at run time; not visible to static analysis, see handoff).

## Expected topology (as `print_topology` shows it, children sorted by name)
`base_test`
```
uvm_test_top  base_test
  env  apb_env
    master  apb_agent          (active)
      drv  apb_driver
      mon  apb_monitor         (ap: uvm_analysis_port)
      sqr  apb_sequencer
    sb  apb_scoreboard         (item_imp: uvm_analysis_imp)
    slave_0  apb_agent         (active; name from $sformatf("slave_%0d", i))
      drv  apb_driver
      mon  apb_monitor
      sqr  apb_sequencer
    slave_1  apb_agent         (active)
      drv  apb_driver
      mon  apb_monitor
      sqr  apb_sequencer
    snoop  apb_agent           (passive: config_db is_active=UVM_PASSIVE; no drv, no sqr)
      mon  apb_monitor
```
`override_test` (extends base_test): identical, except every active agent's driver is `apb_err_driver`
(`master.drv`, `slave_0.drv`, `slave_1.drv`), via `set_type_override_by_type(apb_driver::get_type(), apb_err_driver::get_type())`.

## Expected connections
- `master.drv.seq_item_port -> master.sqr.seq_item_export` (and the same for `slave_0`, `slave_1`; none for `snoop`).
- `master.mon.ap -> sb.item_imp`, `snoop.mon.ap -> sb.item_imp` (slaves' monitors are not connected).
- `tb_top`: `bus` (apb_if) is set into config_db at `uvm_test_top.env.*`, field `vif`; consumers: drv/mon `build_phase` `get`.
