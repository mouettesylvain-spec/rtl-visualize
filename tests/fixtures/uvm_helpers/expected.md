# Expected (top `hlp_tb_top`, UVM 1.2)
Slang: 0 errors with `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (checked by `scripts/validate_fixtures.sh`, skipped without `RTLV_UVM_HOME`).
RTL DB: `hlp_tb_top` (clock, `bus` hlp_if, DUT `hlp_dut`). Run-time topology and the patterns: see README.
Static UVM tree, verbatim `rtlv uvm-tree <cache> --test NAME` (default test without `--test`: `hlp_base_test`, first concrete by name).
TbDb (golden `crates/rtlv-frontend/tests/snapshots/uvm_helpers__uvm_helpers_tbdb.snap`): no class for the `uvm_object`s; `hlp_rsp_sequencer` build `super` (its `new` creates the fifo); `hlp_agent`, `hlp_env`, `hlp_base_test` phases flattened with `super` (helpers followed, UVM base reached); `hlp_big_env`/`hlp_big_test` build flattened `no-super` (own dispatch of the overridden helper), connect inherited.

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
  uvm_test_top.env.wide.driver.seq_item_port -> uvm_test_top.env.wide.sequencer.seq_item_export  SeqItem (data flows back)
virtual interfaces:
  uvm_test_top.env.agent.vif = hlp_tb_top.bus  (set in a module)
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
  uvm_test_top.env.wide.driver.seq_item_port -> uvm_test_top.env.wide.sequencer.seq_item_export  SeqItem (data flows back)
virtual interfaces:
  uvm_test_top.env.agent.vif = hlp_tb_top.bus  (set in a module)
  uvm_test_top.env.agent2.vif = hlp_tb_top.bus  (set in a module)
```
