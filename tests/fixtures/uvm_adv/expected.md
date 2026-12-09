# Expected (top `adv_tb_top`, UVM 1.2)
Slang: 0 errors with `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (checked by `scripts/validate_fixtures.sh`, skipped without `RTLV_UVM_HOME`).
Run-time topology of `adv_test` and the static-view rules: see README (`topology_adv_test.json` is its dump).
Static UVM tree, verbatim `rtlv uvm-tree <cache> --test NAME` (default test without `--test`: `adv_inst_test`, first concrete by name; `adv_base_test` is abstract).

## adv_test
```
test adv_test (--test)
uvm_test_top  adv_test  TEST
  env  adv_env  ENV
    lanes[*]  adv_agent  AGT  [count unknown]  [unknown: $sformatf("lane_%0d_%0d", i, j)]
      drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
        .seq_item_port  SeqItem Port #(adv_item)
      mon  adv_monitor  MON
        .ap  Analysis Port #(adv_item)
      sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
        .seq_item_export  SeqItem Export #(adv_item)
    sb  adv_scoreboard  SB
      .exp_imp  Analysis Imp #(adv_item)
      .act_imp  Analysis Imp #(adv_item)
      .err_get  Get Port #(adv_item)
      err_fifo  uvm_tlm_analysis_fifo#(adv_item)  FIFO
        .blocking_get_export  Get Imp
    sub_in  adv_sub_env  ENV
      agt  adv_agent  AGT
        drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
      cov  adv_cov  SUB
        .analysis_export  Analysis Imp
      mon_[*]  adv_agent  AGT  [count unknown]  [loop over i, count unknown]
        drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
    sub_out  adv_sub_env  ENV
      agt  adv_agent  AGT
        drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
      cov  adv_cov  SUB
        .analysis_export  Analysis Imp
      mon_[*]  adv_agent  AGT  [count unknown]  [loop over i, count unknown]
        drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
    vsqr  adv_vsequencer  SQR
      .seq_item_export  SeqItem Export #(uvm_sequence_item)
connections:
  uvm_test_top.env.sub_in.agt.mon.ap -> uvm_test_top.env.sb.exp_imp  Analysis
  uvm_test_top.env.sub_out.agt.mon.ap -> uvm_test_top.env.sb.act_imp  Analysis
  uvm_test_top.env.lanes[*].drv.seq_item_port -> uvm_test_top.env.lanes[*].sqr.seq_item_export  SeqItem (data flows back)  [only if cfg.is_active == UVM_ACTIVE]
  uvm_test_top.env.sb.err_get -> uvm_test_top.env.sb.err_fifo.blocking_get_export  Get (data flows back)
  uvm_test_top.env.sub_in.agt.mon.ap -> uvm_test_top.env.sub_in.cov.analysis_export  Analysis
  uvm_test_top.env.sub_in.mon_[*].mon.ap -> uvm_test_top.env.sub_in.cov.analysis_export  Analysis  [loop over i, count unknown]
  uvm_test_top.env.sub_in.agt.drv.seq_item_port -> uvm_test_top.env.sub_in.agt.sqr.seq_item_export  SeqItem (data flows back)  [only if cfg.is_active == UVM_ACTIVE]
  uvm_test_top.env.sub_in.mon_[*].drv.seq_item_port -> uvm_test_top.env.sub_in.mon_[*].sqr.seq_item_export  SeqItem (data flows back)  [only if cfg.is_active == UVM_ACTIVE]
  uvm_test_top.env.sub_out.agt.mon.ap -> uvm_test_top.env.sub_out.cov.analysis_export  Analysis
  uvm_test_top.env.sub_out.mon_[*].mon.ap -> uvm_test_top.env.sub_out.cov.analysis_export  Analysis  [loop over i, count unknown]
  uvm_test_top.env.sub_out.agt.drv.seq_item_port -> uvm_test_top.env.sub_out.agt.sqr.seq_item_export  SeqItem (data flows back)  [only if cfg.is_active == UVM_ACTIVE]
  uvm_test_top.env.sub_out.mon_[*].drv.seq_item_port -> uvm_test_top.env.sub_out.mon_[*].sqr.seq_item_export  SeqItem (data flows back)  [only if cfg.is_active == UVM_ACTIVE]
virtual interfaces:
  uvm_test_top.env.sub_in.agt.vif = adv_tb_top.if_in  (set in a module)
  uvm_test_top.env.sub_in.mon_[*].vif = adv_tb_top.if_in  (set in a module)
  uvm_test_top.env.sub_out.agt.vif = adv_tb_top.if_out  (set in a module)
  uvm_test_top.env.sub_out.mon_[*].vif = adv_tb_top.if_out  (set in a module)
issues:
  uvm_test_top.env.lanes[*]: config_db get `vif` has no matching set  (adv_pkg.sv:89)
  uvm_test_top.env: connection: lanes[i][j].mon.ap.connect(sb.err_fifo.analysis_export)  (adv_pkg.sv:215)
```

## adv_inst_test
Tree below; connections and virtual interfaces identical to `adv_test`; issues add, first:
`uvm_test_top: factory override: adv_monitor::type_id::set_inst_override(adv_fast_monitor::get_type(), "env.sub_in.agt.mon", this)  (adv_pkg.sv:257)` (Unknown per ADR-0013).
```
test adv_inst_test (--test)
uvm_test_top  adv_inst_test  TEST
  env  adv_env  ENV
    lanes[*]  adv_agent  AGT  [count unknown]  [unknown: $sformatf("lane_%0d_%0d", i, j)]
      drv  adv_driver  DRV  [only if cfg.is_active == UVM_ACTIVE]
        .seq_item_port  SeqItem Port #(adv_item)
      mon  adv_monitor  MON
        .ap  Analysis Port #(adv_item)
      sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
        .seq_item_export  SeqItem Export #(adv_item)
    sb  adv_strict_scoreboard  SB  (override adv_scoreboard -> adv_strict_scoreboard at uvm_test_top.env.sb by uvm_test_top)
      .exp_imp  Analysis Imp #(adv_item)
      .act_imp  Analysis Imp #(adv_item)
      .err_get  Get Port #(adv_item)
      err_fifo  uvm_tlm_analysis_fifo#(adv_item)  FIFO
        .blocking_get_export  Get Imp
    sub_in  adv_sub_env  ENV
      agt  adv_agent  AGT
        drv  adv_driver  DRV  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
      cov  adv_cov  SUB
        .analysis_export  Analysis Imp
      mon_[*]  adv_agent  AGT  [count unknown]  [loop over i, count unknown]
        drv  adv_driver  DRV  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
    sub_out  adv_sub_env  ENV
      agt  adv_agent  AGT
        drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver at uvm_test_top.env.sub_out.* by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_fast_monitor  MON  (override adv_monitor -> adv_fast_monitor at uvm_test_top.env.sub_out.agt.mon by uvm_test_top)
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
      cov  adv_cov  SUB
        .analysis_export  Analysis Imp
      mon_[*]  adv_agent  AGT  [count unknown]  [loop over i, count unknown]
        drv  adv_fast_driver  DRV  (override adv_driver -> adv_fast_driver at uvm_test_top.env.sub_out.* by uvm_test_top)  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_port  SeqItem Port #(adv_item)
        mon  adv_monitor  MON
          .ap  Analysis Port #(adv_item)
        sqr  adv_sequencer  SQR  [only if cfg.is_active == UVM_ACTIVE]
          .seq_item_export  SeqItem Export #(adv_item)
    vsqr  adv_vsequencer  SQR
      .seq_item_export  SeqItem Export #(uvm_sequence_item)
```
