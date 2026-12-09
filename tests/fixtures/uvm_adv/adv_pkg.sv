// T37 review fixture: common real-world UVM styles the extractor must survive (original code).
package adv_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"

  `uvm_analysis_imp_decl(_exp)
  `uvm_analysis_imp_decl(_act)

  class adv_item extends uvm_sequence_item;
    rand bit [7:0] data;
    `uvm_object_utils(adv_item)
    function new(string name = "adv_item");
      super.new(name);
    endfunction
  endclass

  // Agent configuration object: is_active lives here, not in config_db.
  class adv_agent_cfg extends uvm_object;
    `uvm_object_utils(adv_agent_cfg)
    uvm_active_passive_enum is_active = UVM_ACTIVE;
    function new(string name = "adv_agent_cfg");
      super.new(name);
    endfunction
  endclass

  class adv_sequencer extends uvm_sequencer #(adv_item);
    `uvm_component_utils(adv_sequencer)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  // vif is assigned by the agent (no config_db get here).
  class adv_driver extends uvm_driver #(adv_item);
    `uvm_component_utils(adv_driver)
    virtual adv_if vif;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    task run_phase(uvm_phase phase);
      forever begin
        seq_item_port.get_next_item(req);
        @(posedge vif.clk);
        vif.data  <= req.data;
        vif.valid <= 1'b1;
        seq_item_port.item_done();
      end
    endtask
  endclass

  class adv_fast_driver extends adv_driver;
    `uvm_component_utils(adv_fast_driver)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class adv_monitor extends uvm_monitor;
    `uvm_component_utils(adv_monitor)
    virtual adv_if vif;
    uvm_analysis_port #(adv_item) ap;
    function new(string name, uvm_component parent);
      super.new(name, parent);
      ap = new("ap", this);
    endfunction
  endclass

  class adv_fast_monitor extends adv_monitor;
    `uvm_component_utils(adv_fast_monitor)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class adv_agent extends uvm_agent;
    `uvm_component_utils(adv_agent)
    adv_agent_cfg  cfg;
    virtual adv_if vif;
    adv_driver     drv;
    adv_sequencer  sqr;
    adv_monitor    mon;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      if (!uvm_config_db#(adv_agent_cfg)::get(this, "", "cfg", cfg))
        cfg = adv_agent_cfg::type_id::create("cfg");
      if (!uvm_config_db#(virtual adv_if)::get(this, "", "vif", vif))
        `uvm_fatal("NOVIF", "adv_agent: no vif")
      mon = new("mon", this);
      if (cfg.is_active == UVM_ACTIVE) begin
        drv = adv_driver::type_id::create("drv", this);
        sqr = adv_sequencer::type_id::create("sqr", this);
      end
    endfunction
    function void connect_phase(uvm_phase phase);
      super.connect_phase(phase);
      mon.vif = vif;
      if (cfg.is_active == UVM_ACTIVE) begin
        drv.vif = vif;
        drv.seq_item_port.connect(sqr.seq_item_export);
      end
    endfunction
  endclass

  class adv_cov extends uvm_subscriber #(adv_item);
    `uvm_component_utils(adv_cov)
    int unsigned n;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void write(adv_item t);
      n++;
    endfunction
  endclass

  class adv_scoreboard extends uvm_scoreboard;
    `uvm_component_utils(adv_scoreboard)
    uvm_analysis_imp_exp #(adv_item, adv_scoreboard) exp_imp;
    uvm_analysis_imp_act #(adv_item, adv_scoreboard) act_imp;
    uvm_tlm_analysis_fifo #(adv_item) err_fifo;
    uvm_blocking_get_port #(adv_item) err_get;
    // Child component created in the constructor.
    function new(string name, uvm_component parent);
      super.new(name, parent);
      err_fifo = new("err_fifo", this);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      exp_imp  = new("exp_imp", this);
      act_imp  = new("act_imp", this);
      err_get  = new("err_get", this);
    endfunction
    function void connect_phase(uvm_phase phase);
      err_get.connect(err_fifo.blocking_get_export);
    endfunction
    function void write_exp(adv_item t);
    endfunction
    function void write_act(adv_item t);
    endfunction
  endclass

  class adv_strict_scoreboard extends adv_scoreboard;
    `uvm_component_utils(adv_strict_scoreboard)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  // Virtual sequencer: sequencer handles, not children.
  class adv_vsequencer extends uvm_sequencer;
    `uvm_component_utils(adv_vsequencer)
    adv_sequencer in_sqr;
    adv_sequencer out_sqr;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class adv_sub_env extends uvm_env;
    `uvm_component_utils(adv_sub_env)
    int unsigned n_mons = 2;
    adv_agent    agt;
    adv_agent    mons[];
    adv_cov      cov;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      agt = adv_agent::type_id::create("agt", this);
      mons = new[n_mons];
      foreach (mons[i]) begin
        adv_agent_cfg c = adv_agent_cfg::type_id::create($sformatf("mon_cfg_%0d", i));
        c.is_active = UVM_PASSIVE;
        uvm_config_db#(adv_agent_cfg)::set(this, $sformatf("mon_%0d", i), "cfg", c);
        mons[i] = adv_agent::type_id::create($sformatf("mon_%0d", i), this);
      end
      cov = adv_cov::type_id::create("cov", this);
    endfunction
    function void connect_phase(uvm_phase phase);
      agt.mon.ap.connect(cov.analysis_export);
      foreach (mons[i]) mons[i].mon.ap.connect(cov.analysis_export);
    endfunction
  endclass

  class adv_env extends uvm_env;
    `uvm_component_utils(adv_env)
    adv_sub_env    sub_in;
    adv_sub_env    sub_out;
    adv_scoreboard sb;
    adv_vsequencer vsqr;
    adv_agent      lanes[2][];
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      sub_in  = adv_sub_env::type_id::create("sub_in", this);
      sub_out = new("sub_out", this);
      sb      = adv_scoreboard::type_id::create("sb", this);
      vsqr    = adv_vsequencer::type_id::create("vsqr", this);
      for (int i = 0; i < 2; i++) begin
        lanes[i] = new[3];
        for (int j = 0; j < lanes[i].size(); j++)
          lanes[i][j] = adv_agent::type_id::create($sformatf("lane_%0d_%0d", i, j), this);
      end
    endfunction
    function void connect_phase(uvm_phase phase);
      sub_in.agt.mon.ap.connect(sb.exp_imp);
      sub_out.agt.mon.ap.connect(sb.act_imp);
      vsqr.in_sqr  = sub_in.agt.sqr;
      vsqr.out_sqr = sub_out.agt.sqr;
      foreach (lanes[i, j]) lanes[i][j].mon.ap.connect(sb.err_fifo.analysis_export);
    endfunction
  endclass

  // Abstract base test: never the default test.
  virtual class adv_base_test extends uvm_test;
    adv_env       env;
    adv_agent_cfg in_cfg;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      in_cfg = adv_agent_cfg::type_id::create("in_cfg");
      uvm_config_db#(adv_agent_cfg)::set(this, "env.sub_in.agt", "cfg", in_cfg);
      env = adv_env::type_id::create("env", this);
    endfunction
  endclass

  // Type override by name (component method).
  class adv_test extends adv_base_test;
    `uvm_component_utils(adv_test)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      set_type_override("adv_driver", "adv_fast_driver");
      super.build_phase(phase);
    endfunction
  endclass

  // Instance overrides: component method by type and by name, factory by name, type_id helper.
  class adv_inst_test extends adv_base_test;
    `uvm_component_utils(adv_inst_test)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      uvm_factory f = uvm_factory::get();
      set_inst_override_by_type("env.sub_out.*", adv_driver::get_type(), adv_fast_driver::get_type());
      set_inst_override("env.sb", "adv_scoreboard", "adv_strict_scoreboard");
      f.set_inst_override_by_name("adv_monitor", "adv_fast_monitor", "uvm_test_top.env.sub_out.agt.mon");
      adv_monitor::type_id::set_inst_override(adv_fast_monitor::get_type(), "env.sub_in.agt.mon", this);
      super.build_phase(phase);
    endfunction
  endclass
endpackage
