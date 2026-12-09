// Small UVM testbench package for the APB slave (spike fixture, original code).
package apb_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"

  class apb_item extends uvm_sequence_item;
    rand bit [7:0]  addr;
    rand bit [31:0] data;
    rand bit        write;
    `uvm_object_utils(apb_item)
    function new(string name = "apb_item");
      super.new(name);
    endfunction
  endclass

  class apb_seq extends uvm_sequence #(apb_item);
    `uvm_object_utils(apb_seq)
    int unsigned count = 4;
    function new(string name = "apb_seq");
      super.new(name);
    endfunction
    task body();
      repeat (count) begin
        req = apb_item::type_id::create("req");
        start_item(req);
        void'(req.randomize());
        finish_item(req);
      end
    endtask
  endclass

  class apb_sequencer extends uvm_sequencer #(apb_item);
    `uvm_component_utils(apb_sequencer)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class apb_driver extends uvm_driver #(apb_item);
    `uvm_component_utils(apb_driver)
    virtual apb_if vif;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      if (!uvm_config_db#(virtual apb_if)::get(this, "", "vif", vif))
        `uvm_fatal("NOVIF", "apb_driver: no virtual interface")
    endfunction
    task run_phase(uvm_phase phase);
      forever begin
        seq_item_port.get_next_item(req);
        @(posedge vif.pclk);
        vif.psel   <= 1'b1;
        vif.paddr  <= req.addr;
        vif.pwrite <= req.write;
        vif.pwdata <= req.data;
        @(posedge vif.pclk);
        vif.penable <= 1'b1;
        @(posedge vif.pclk);
        vif.psel    <= 1'b0;
        vif.penable <= 1'b0;
        seq_item_port.item_done();
      end
    endtask
  endclass

  // Used only by override_test.
  class apb_err_driver extends apb_driver;
    `uvm_component_utils(apb_err_driver)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class apb_monitor extends uvm_monitor;
    `uvm_component_utils(apb_monitor)
    virtual apb_if vif;
    uvm_analysis_port #(apb_item) ap;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      ap = new("ap", this);
      void'(uvm_config_db#(virtual apb_if)::get(this, "", "vif", vif));
    endfunction
    task run_phase(uvm_phase phase);
      apb_item it;
      forever begin
        @(posedge vif.pclk);
        if (vif.psel && vif.penable) begin
          it = apb_item::type_id::create("it");
          it.addr  = vif.paddr;
          it.write = vif.pwrite;
          it.data  = vif.pwrite ? vif.pwdata : vif.prdata;
          ap.write(it);
        end
      end
    endtask
  endclass

  class apb_agent extends uvm_agent;
    `uvm_component_utils(apb_agent)
    apb_sequencer sqr;
    apb_driver    drv;
    apb_monitor   mon;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      mon = apb_monitor::type_id::create("mon", this);
      if (get_is_active() == UVM_ACTIVE) begin
        sqr = apb_sequencer::type_id::create("sqr", this);
        drv = apb_driver::type_id::create("drv", this);
      end
    endfunction
    function void connect_phase(uvm_phase phase);
      if (get_is_active() == UVM_ACTIVE)
        drv.seq_item_port.connect(sqr.seq_item_export);
    endfunction
  endclass

  class apb_scoreboard extends uvm_scoreboard;
    `uvm_component_utils(apb_scoreboard)
    uvm_analysis_imp #(apb_item, apb_scoreboard) item_imp;
    int unsigned n_items;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      item_imp = new("item_imp", this);
    endfunction
    function void write(apb_item t);
      n_items++;
    endfunction
  endclass

  class apb_env extends uvm_env;
    `uvm_component_utils(apb_env)
    localparam int N = 2;
    apb_agent      master;
    apb_agent      snoop;
    apb_agent      slaves[N];
    apb_scoreboard sb;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      master = apb_agent::type_id::create("master", this);
      uvm_config_db#(uvm_active_passive_enum)::set(this, "snoop", "is_active", UVM_PASSIVE);
      snoop = apb_agent::type_id::create("snoop", this);
      for (int i = 0; i < N; i++)
        slaves[i] = apb_agent::type_id::create($sformatf("slave_%0d", i), this);
      sb = apb_scoreboard::type_id::create("sb", this);
    endfunction
    function void connect_phase(uvm_phase phase);
      master.mon.ap.connect(sb.item_imp);
      snoop.mon.ap.connect(sb.item_imp);
    endfunction
  endclass

  class base_test extends uvm_test;
    `uvm_component_utils(base_test)
    apb_env env;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      env = apb_env::type_id::create("env", this);
    endfunction
    function void end_of_elaboration_phase(uvm_phase phase);
      uvm_top.print_topology();
    endfunction
    task run_phase(uvm_phase phase);
      apb_seq seq;
      phase.raise_objection(this);
      seq = apb_seq::type_id::create("seq");
      seq.start(env.master.sqr);
      phase.drop_objection(this);
    endtask
  endclass

  class override_test extends base_test;
    `uvm_component_utils(override_test)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      set_type_override_by_type(apb_driver::get_type(), apb_err_driver::get_type());
      super.build_phase(phase);
    endfunction
  endclass
endpackage
