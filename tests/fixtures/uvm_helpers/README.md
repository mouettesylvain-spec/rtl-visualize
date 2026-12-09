# uvm_helpers (T43 fixture)
Original UVM 1.2 testbench reproducing the patterns found in the ibex and CVA6 (core-v-verif) testbenches that the static extraction (ADR-0013, "Amended after the ibex/CVA6 trial") must handle. Used by `crates/rtlv-frontend/tests/uvm_helpers.rs`, `crates/rtlv-frontend/tests/helper_parity.rs` and `scripts/validate_fixtures.sh` (all need `RTLV_UVM_HOME`).
**Top:** `hlp_tb_top`
**Extra slang flags:** `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (UVM first; then `hlp_dut.sv hlp_if.sv hlp_pkg.sv hlp_tb_top.sv`)

Files: `hlp_if.sv`, `hlp_dut.sv` (RTL), `hlp_pkg.sv` (all classes), `hlp_tb_top.sv` (vif set for `uvm_test_top.env.*`, `run_test()` without a name).

Patterns:
- core-v-verif style: `build_phase`/`connect_phase` declared `extern virtual` and defined out of class, delegating to `extern virtual` helpers (`hlp_base_test`: `create_cfg`/`create_cntxt`/`create_env`; `hlp_env`: `create_components` -> `create_agents`, `this.connect_scoreboard()`; `hlp_agent`: `get_and_set_cfg`, `create_components`, `connect_sequencer_and_driver`).
- Derived classes overriding one helper only: `hlp_big_test::create_env` (inherited `build_phase` calls it), `hlp_big_env::create_agents` (calls `super.create_agents()`, adds `agent2`, sets it passive).
- `uvm_object` configuration/context objects created with `this` as parent (`env_cfg`, `env_cntxt`, `cntxt`, agent `cfg`): not components.
- Typedef'd specializations: `typedef uvm_sequencer#(hlp_item) hlp_sequencer` (Sequencer) and `typedef hlp_param_agent#(16) hlp_wide_agent` (Agent).
- ibex fifo pattern: `hlp_rsp_sequencer` has no `build_phase`; its `uvm_tlm_analysis_fifo` member `addr_ph_port` is created in `new` as `"addr_ph_port_sequencer"`, and the agent connects `monitor.addr_ph_port` to `sequencer.addr_ph_port.analysis_export`.

## Expected run-time topology, `hlp_big_test` (children sorted by name)
```
uvm_test_top  hlp_big_test
  env  hlp_big_env
    agent  hlp_agent  (active: driver, monitor, sequencer with fifo addr_ph_port_sequencer)
    agent2  hlp_agent  (passive: monitor only)
    sb  hlp_scoreboard  (req_fifo)
    wide  hlp_param_agent#(16)  (active: driver, monitor, sequencer uvm_sequencer#(hlp_item))
```
`hlp_base_test`: the same with `env` an `hlp_env` and no `agent2`. No configuration object (`env_cfg`, `env_cntxt`, `cntxt`, `cfg`) is a component.
Connections: `agent.monitor.ap -> sb.req_fifo.analysis_export`, `*.driver.seq_item_port -> *.sequencer.seq_item_export` in active agents, `agent.monitor.addr_ph_port -> agent.sequencer.addr_ph_port_sequencer.analysis_export`. vifs: `env.agent.vif`, `env.agent2.vif` = `hlp_tb_top.bus`.
