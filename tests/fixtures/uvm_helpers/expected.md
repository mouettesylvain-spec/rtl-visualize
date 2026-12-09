# Expected (top `hlp_tb_top`, UVM 1.2)
Slang: 0 errors with `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (checked by `scripts/validate_fixtures.sh`, skipped without `RTLV_UVM_HOME`).
RTL DB: `hlp_tb_top` (clock, `bus` hlp_if, DUT `hlp_dut`). Run-time topology and the patterns: see README.
Static UVM tree, verbatim `rtlv uvm-tree <cache> --test NAME` (default test without `--test`: `hlp_base_test`, first concrete by name).
TbDb (golden `crates/rtlv-frontend/tests/snapshots/uvm_helpers__uvm_helpers_tbdb.snap`): no class for the `uvm_object`s; `hlp_rsp_sequencer` build `super` (its `new` creates the fifo); `hlp_agent`, `hlp_env`, `hlp_base_test` phases flattened with `super` (helpers followed, UVM base reached); `hlp_big_env`/`hlp_big_test` build flattened `no-super+uvm` (own dispatch of the overridden helper), connect inherited. T46: `hlp_base_agent#(hlp_driver,hlp_rsp_sequencer,hlp_monitor,hlp_host_driver)` and `hlp_mid_agent#(..)` named with the actual types (`MON_T` default); their children are the actual classes; the if/else `driver` is one child `hlp_host_driver` with condition `get_is_active() == UVM_ACTIVE && (host_mode ? hlp_host_driver : hlp_driver)`. T47: one diagnostic `uvm_config_db field is not a literal: `HLP_VIF_SET(bus_vif, 0)` at `hlp_tb_top.sv:17:5` (an issue of every tree); `hlp_macro_env` (unused) has child `extra` with unknown name `` `HLP_CREATE(extra, hlp_agent, 1) `` at `hlp_pkg.sv:307:7`. T45: `hlp_sub_agent` build `no-super+uvm` (flattened through `hlp_agent`, chain reaches `uvm_agent`), so the passive `agent3` has no driver/sequencer; `hlp_big_env`/`hlp_big_test` builds are `no-super+uvm` as well.

## hlp_base_test
```
test hlp_base_test (--test)
uvm_test_top  hlp_base_test  TEST
  env  hlp_env  ENV
    agent  hlp_agent  AGT
      driver  hlp_driver  DRV
        .seq_item_port  SeqItem Port #(hlp_item)
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      sequencer  hlp_rsp_sequencer  SQR
        .seq_item_export  SeqItem Export #(hlp_item)
        addr_ph_port_sequencer  uvm_tlm_analysis_fifo#(hlp_item)  FIFO
          .analysis_export  Analysis Imp
    kv  hlp_kv_agent  AGT
      driver  hlp_host_driver  DRV  [only if get_is_active() == UVM_ACTIVE && (host_mode ? hlp_host_driver : hlp_driver)]
        .seq_item_port  SeqItem Port #(hlp_item)
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      sequencer  hlp_rsp_sequencer  SQR
        .seq_item_export  SeqItem Export #(hlp_item)
        addr_ph_port_sequencer  uvm_tlm_analysis_fifo#(hlp_item)  FIFO
          .analysis_export  Analysis Imp
    sb  hlp_scoreboard  SB  [only if cfg.has_scoreboard]
      req_fifo  uvm_tlm_analysis_fifo#(hlp_item)  FIFO
        .analysis_export  Analysis Imp
    wide  hlp_param_agent#(16)  AGT
      driver  hlp_driver  DRV
        .seq_item_port  SeqItem Port #(hlp_item)
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      sequencer  uvm_sequencer#(hlp_item)  SQR
        .seq_item_export  SeqItem Export
connections:
  uvm_test_top.env.agent.monitor.ap -> uvm_test_top.env.sb.req_fifo.analysis_export  Analysis  [only if cfg.has_scoreboard]
  uvm_test_top.env.agent.driver.seq_item_port -> uvm_test_top.env.agent.sequencer.seq_item_export  SeqItem (data flows back)
  uvm_test_top.env.agent.monitor.addr_ph_port -> uvm_test_top.env.agent.sequencer.addr_ph_port_sequencer.analysis_export  Analysis
  uvm_test_top.env.kv.driver.seq_item_port -> uvm_test_top.env.kv.sequencer.seq_item_export  SeqItem (data flows back)  [only if get_is_active() == UVM_ACTIVE && (host_mode ? hlp_host_driver : hlp_driver)]
  uvm_test_top.env.kv.monitor.addr_ph_port -> uvm_test_top.env.kv.sequencer.addr_ph_port_sequencer.analysis_export  Analysis
  uvm_test_top.env.wide.driver.seq_item_port -> uvm_test_top.env.wide.sequencer.seq_item_export  SeqItem (data flows back)
virtual interfaces:
  uvm_test_top.env.agent.vif = hlp_tb_top.bus  (set in a module)
issues:
  testbench: uvm_config_db field is not a literal: `HLP_VIF_SET(bus_vif, 0)  (hlp_tb_top.sv:17)
```

## hlp_big_test
```
test hlp_big_test (--test)
uvm_test_top  hlp_big_test  TEST
  env  hlp_big_env  ENV
    agent  hlp_agent  AGT
      driver  hlp_driver  DRV
        .seq_item_port  SeqItem Port #(hlp_item)
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      sequencer  hlp_rsp_sequencer  SQR
        .seq_item_export  SeqItem Export #(hlp_item)
        addr_ph_port_sequencer  uvm_tlm_analysis_fifo#(hlp_item)  FIFO
          .analysis_export  Analysis Imp
    agent2  hlp_agent  AGT
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
    agent3  hlp_sub_agent  AGT
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      monitor2  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
    kv  hlp_kv_agent  AGT
      driver  hlp_host_driver  DRV  [only if get_is_active() == UVM_ACTIVE && (host_mode ? hlp_host_driver : hlp_driver)]
        .seq_item_port  SeqItem Port #(hlp_item)
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      sequencer  hlp_rsp_sequencer  SQR
        .seq_item_export  SeqItem Export #(hlp_item)
        addr_ph_port_sequencer  uvm_tlm_analysis_fifo#(hlp_item)  FIFO
          .analysis_export  Analysis Imp
    sb  hlp_scoreboard  SB  [only if cfg.has_scoreboard]
      req_fifo  uvm_tlm_analysis_fifo#(hlp_item)  FIFO
        .analysis_export  Analysis Imp
    wide  hlp_param_agent#(16)  AGT
      driver  hlp_driver  DRV
        .seq_item_port  SeqItem Port #(hlp_item)
      monitor  hlp_monitor  MON
        .ap  Analysis Port #(hlp_item)
        .addr_ph_port  Analysis Port #(hlp_item)
      sequencer  uvm_sequencer#(hlp_item)  SQR
        .seq_item_export  SeqItem Export
connections:
  uvm_test_top.env.agent.monitor.ap -> uvm_test_top.env.sb.req_fifo.analysis_export  Analysis  [only if cfg.has_scoreboard]
  uvm_test_top.env.agent.driver.seq_item_port -> uvm_test_top.env.agent.sequencer.seq_item_export  SeqItem (data flows back)
  uvm_test_top.env.agent.monitor.addr_ph_port -> uvm_test_top.env.agent.sequencer.addr_ph_port_sequencer.analysis_export  Analysis
  uvm_test_top.env.kv.driver.seq_item_port -> uvm_test_top.env.kv.sequencer.seq_item_export  SeqItem (data flows back)  [only if get_is_active() == UVM_ACTIVE && (host_mode ? hlp_host_driver : hlp_driver)]
  uvm_test_top.env.kv.monitor.addr_ph_port -> uvm_test_top.env.kv.sequencer.addr_ph_port_sequencer.analysis_export  Analysis
  uvm_test_top.env.wide.driver.seq_item_port -> uvm_test_top.env.wide.sequencer.seq_item_export  SeqItem (data flows back)
virtual interfaces:
  uvm_test_top.env.agent.vif = hlp_tb_top.bus  (set in a module)
  uvm_test_top.env.agent2.vif = hlp_tb_top.bus  (set in a module)
  uvm_test_top.env.agent3.vif = hlp_tb_top.bus  (set in a module)
issues:
  testbench: uvm_config_db field is not a literal: `HLP_VIF_SET(bus_vif, 0)  (hlp_tb_top.sv:17)
```
