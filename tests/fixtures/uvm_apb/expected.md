# Expected (top `tb_top`, UVM 1.2)
Slang: 0 errors with `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (checked by `scripts/validate_fixtures.sh`, skipped without `RTLV_UVM_HOME`).
RTL DB: `tb_top` (clock/reset, `bus` apb_if, DUT `apb_slave`). Run-time topology and connections: see README.
Static UVM tree, verbatim `rtlv uvm-tree <cache> --test NAME` (default test without `--test`: `base_test`, first concrete test class).

## base_test
```
test base_test (--test)
uvm_test_top  base_test  TEST
  env  apb_env  ENV
    master  apb_agent  AGT
      drv  apb_driver  DRV
        .seq_item_port  SeqItem Port #(apb_item)
      mon  apb_monitor  MON
        .ap  Analysis Port #(apb_item)
      sqr  apb_sequencer  SQR
        .seq_item_export  SeqItem Export #(apb_item)
    sb  apb_scoreboard  SB
      .item_imp  Analysis Imp #(apb_item)
    slave_0  apb_agent  AGT
      drv  apb_driver  DRV
        .seq_item_port  SeqItem Port #(apb_item)
      mon  apb_monitor  MON
        .ap  Analysis Port #(apb_item)
      sqr  apb_sequencer  SQR
        .seq_item_export  SeqItem Export #(apb_item)
    slave_1  apb_agent  AGT
      drv  apb_driver  DRV
        .seq_item_port  SeqItem Port #(apb_item)
      mon  apb_monitor  MON
        .ap  Analysis Port #(apb_item)
      sqr  apb_sequencer  SQR
        .seq_item_export  SeqItem Export #(apb_item)
    snoop  apb_agent  AGT
      mon  apb_monitor  MON
        .ap  Analysis Port #(apb_item)
connections:
  uvm_test_top.env.master.mon.ap -> uvm_test_top.env.sb.item_imp  Analysis
  uvm_test_top.env.snoop.mon.ap -> uvm_test_top.env.sb.item_imp  Analysis
  uvm_test_top.env.master.drv.seq_item_port -> uvm_test_top.env.master.sqr.seq_item_export  SeqItem (data flows back)
  uvm_test_top.env.slave_0.drv.seq_item_port -> uvm_test_top.env.slave_0.sqr.seq_item_export  SeqItem (data flows back)
  uvm_test_top.env.slave_1.drv.seq_item_port -> uvm_test_top.env.slave_1.sqr.seq_item_export  SeqItem (data flows back)
virtual interfaces:
  uvm_test_top.env.master.drv.vif = tb_top.bus  (set in a module)
  uvm_test_top.env.master.mon.vif = tb_top.bus  (set in a module)
  uvm_test_top.env.slave_0.drv.vif = tb_top.bus  (set in a module)
  uvm_test_top.env.slave_0.mon.vif = tb_top.bus  (set in a module)
  uvm_test_top.env.slave_1.drv.vif = tb_top.bus  (set in a module)
  uvm_test_top.env.slave_1.mon.vif = tb_top.bus  (set in a module)
  uvm_test_top.env.snoop.mon.vif = tb_top.bus  (set in a module)
```

## override_test
Identical to `base_test` except the header and the three driver lines (`master`, `slave_0`, `slave_1`):
```
test override_test (--test)
uvm_test_top  override_test  TEST
      drv  apb_err_driver  DRV  (override apb_driver -> apb_err_driver by uvm_test_top)
```
