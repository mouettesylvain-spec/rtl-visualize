# uvm_adv (T37 review fixture)
Original UVM 1.2 testbench in common real-world styles the static extraction (ADR-0013) must survive. Used by `crates/rtlv-bench/tests/uvm_review.rs`, `crates/rtlv-frontend/tests/helper_parity.rs` and `helper/test/compare.py` (all need `RTLV_UVM_HOME`).
**Top:** `adv_tb_top`
**Extra slang flags:** `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (UVM first; then `adv_if.sv adv_dut.sv adv_pkg.sv adv_tb_top.sv`)

Files: `adv_if.sv`, `adv_dut.sv` (RTL), `adv_pkg.sv` (all classes), `adv_tb_top.sv` (two interfaces; vif sets with `null` and `uvm_root::get()`; `run_test()` without a name), `topology_adv_test.json` (HAND-WRITTEN dump of a `+UVM_TESTNAME=adv_test` run, following UVM 1.2 internals: run-time port names such as `cov.analysis_imp` and `err_fifo.get_peek_export`, library type names such as `uvm_tlm_analysis_fifo #(T)`).

Styles: `uvm_analysis_imp_decl(_exp/_act)` imps; `uvm_tlm_analysis_fifo` child of the scoreboard created in its constructor plus a `uvm_blocking_get_port` to it; `uvm_subscriber` coverage fed through its built-in `analysis_export`; agent `cfg` object holding `is_active` (`cfg.is_active == UVM_ACTIVE`); vif got by the agent and assigned to driver/monitor in `connect_phase`; virtual sequencer holding sequencer handles; env inside env, one created with `new`; `foreach` over a dynamic array (`new[n_mons]`); nested `for` with `.size()` and a two-variable `$sformatf` name; multi-dimensional `foreach` connect; abstract `virtual class` base test; type override by name (`set_type_override`), instance overrides by type and by name (component methods, relative), by name through a `uvm_factory` handle (absolute), and `T::type_id::set_inst_override` (Unknown per ADR-0013).

## Expected run-time topology, `adv_test` (children sorted by name)
```
uvm_test_top  adv_test
  env  adv_env
    lane_0_0 .. lane_1_2  adv_agent  (6; active: drv adv_fast_driver, mon, sqr)
    sb  adv_scoreboard  (exp_imp, act_imp, err_get -> err_fifo)
      err_fifo  uvm_tlm_analysis_fifo #(T)
    sub_in  adv_sub_env
      agt  adv_agent  (active: in_cfg from the test; drv adv_fast_driver, mon, sqr)
      cov  adv_cov
      mon_0, mon_1  adv_agent  (passive through their cfg objects: mon only)
    sub_out  adv_sub_env  (same as sub_in; agt active by the default cfg)
    vsqr  adv_vsequencer  (in_sqr/out_sqr are handles, not children)
```
Static view (what a correct extraction can know): `drv`/`sqr` of every agent Conditional on `cfg.is_active`; `mon[*]` and `lanes[*]` one stacked node each (count unknown; `lanes[*]` name Unknown); no vif binding on drivers or monitors; `adv_base_test` is abstract and never the default test (`adv_inst_test` is, first concrete by name).
Connections: `sub_in.agt.mon.ap -> sb.exp_imp`, `sub_out.agt.mon.ap -> sb.act_imp`, every `lane_*.mon.ap -> sb.err_fifo.analysis_export`, `sub_*.{agt,mon_*}.mon.ap -> sub_*.cov.analysis_export` (run time: `analysis_imp`), `sb.err_get -> sb.err_fifo.blocking_get_export` (run time: `get_peek_export`), `drv.seq_item_port -> sqr.seq_item_export` in active agents.
