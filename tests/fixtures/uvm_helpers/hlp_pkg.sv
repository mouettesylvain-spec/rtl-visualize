// T43 fixture: testbench patterns found in ibex and core-v-verif (CVA6) testbenches.
package hlp_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"

  class hlp_item extends uvm_sequence_item;
    rand bit [15:0] addr;
    `uvm_object_utils(hlp_item)
    function new(string name = "hlp_item");
      super.new(name);
    endfunction
  endclass

  // Configuration objects: created with `this` as the parent, still not components.
  class hlp_agent_cfg extends uvm_object;
    uvm_active_passive_enum is_active = UVM_ACTIVE;
    `uvm_object_utils(hlp_agent_cfg)
    function new(string name = "hlp_agent_cfg");
      super.new(name);
    endfunction
  endclass

  class hlp_env_cfg extends uvm_object;
    bit has_scoreboard = 1;
    `uvm_object_utils(hlp_env_cfg)
    function new(string name = "hlp_env_cfg");
      super.new(name);
    endfunction
  endclass

  class hlp_env_cntxt extends uvm_object;
    int unsigned n_reqs;
    `uvm_object_utils(hlp_env_cntxt)
    function new(string name = "hlp_env_cntxt");
      super.new(name);
    endfunction
  endclass

  // A sequencer type that is only a typedef of a UVM specialization.
  typedef uvm_sequencer#(hlp_item) hlp_sequencer;

  class hlp_driver extends uvm_driver#(hlp_item);
    `uvm_component_utils(hlp_driver)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class hlp_monitor extends uvm_monitor;
    uvm_analysis_port#(hlp_item) ap;
    uvm_analysis_port#(hlp_item) addr_ph_port;
    `uvm_component_utils(hlp_monitor)
    function new(string name, uvm_component parent);
      super.new(name, parent);
      ap = new("ap", this);
      addr_ph_port = new("addr_ph_port_monitor", this);
    endfunction
  endclass

  // ibex pattern: a sequencer without build_phase whose fifo is created in `new` under
  // another name than its member.
  class hlp_rsp_sequencer extends uvm_sequencer#(hlp_item);
    uvm_tlm_analysis_fifo#(hlp_item) addr_ph_port;
    `uvm_component_utils(hlp_rsp_sequencer)
    function new(string name, uvm_component parent);
      super.new(name, parent);
      addr_ph_port = new("addr_ph_port_sequencer", this);
    endfunction
  endclass

  // core-v-verif style agent: build_phase and connect_phase delegate to extern helpers.
  class hlp_agent extends uvm_agent;
    hlp_agent_cfg     cfg;
    hlp_monitor       monitor;
    hlp_driver        driver;
    hlp_rsp_sequencer sequencer;
    virtual hlp_if    vif;
    `uvm_component_utils(hlp_agent)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    extern virtual function void build_phase(uvm_phase phase);
    extern virtual function void connect_phase(uvm_phase phase);
    extern virtual function void get_and_set_cfg();
    extern virtual function void create_components();
    extern virtual function void connect_sequencer_and_driver();
  endclass

  function void hlp_agent::build_phase(uvm_phase phase);
    super.build_phase(phase);
    get_and_set_cfg();
    create_components();
  endfunction

  function void hlp_agent::connect_phase(uvm_phase phase);
    super.connect_phase(phase);
    if (get_is_active() == UVM_ACTIVE) begin
      connect_sequencer_and_driver();
    end
  endfunction

  function void hlp_agent::get_and_set_cfg();
    void'(uvm_config_db#(hlp_agent_cfg)::get(this, "", "cfg", cfg));
    void'(uvm_config_db#(virtual hlp_if)::get(this, "", "vif", vif));
    if (cfg == null) cfg = hlp_agent_cfg::type_id::create("cfg", this);
  endfunction

  function void hlp_agent::create_components();
    monitor = hlp_monitor::type_id::create("monitor", this);
    if (get_is_active() == UVM_ACTIVE) begin
      driver    = hlp_driver::type_id::create("driver", this);
      sequencer = hlp_rsp_sequencer::type_id::create("sequencer", this);
    end
  endfunction

  function void hlp_agent::connect_sequencer_and_driver();
    driver.seq_item_port.connect(sequencer.seq_item_export);
    monitor.addr_ph_port.connect(sequencer.addr_ph_port.analysis_export);
  endfunction

  // T45: overrides one helper of hlp_agent, so its (inherited) build_phase is recorded
  // flattened `no-super` (hlp_agent records its own); the inlined chain still reaches
  // uvm_agent's build_phase, so is_active applies (agent3 is configured passive).
  class hlp_sub_agent extends hlp_agent;
    hlp_monitor monitor2;
    `uvm_component_utils(hlp_sub_agent)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void create_components();
      super.create_components();
      monitor2 = hlp_monitor::type_id::create("monitor2", this);
    endfunction
  endclass

  // A parameterized agent used only through a typedef of one specialization.
  class hlp_param_agent #(int W = 8) extends uvm_agent;
    hlp_monitor   monitor;
    hlp_driver    driver;
    hlp_sequencer sequencer;
    `uvm_component_param_utils(hlp_param_agent#(W))
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      monitor = hlp_monitor::type_id::create("monitor", this);
      if (get_is_active() == UVM_ACTIVE) begin
        driver    = hlp_driver::type_id::create("driver", this);
        sequencer = hlp_sequencer::type_id::create("sequencer", this);
      end
    endfunction
    virtual function void connect_phase(uvm_phase phase);
      super.connect_phase(phase);
      if (get_is_active() == UVM_ACTIVE) driver.seq_item_port.connect(sequencer.seq_item_export);
    endfunction
  endclass

  typedef hlp_param_agent#(16) hlp_wide_agent;

  class hlp_scoreboard extends uvm_scoreboard;
    uvm_tlm_analysis_fifo#(hlp_item) req_fifo;
    `uvm_component_utils(hlp_scoreboard)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      req_fifo = new("req_fifo", this);
    endfunction
  endclass

  // T46, lowRISC dv_base_agent style: children typed and created through type
  // parameters; `HOST_DRV_T` defaults to `DRV_T`; the same `driver` is created in both
  // branches of an if/else (into a `DRV_T` handle, the host branch with a derived class).
  class hlp_host_driver extends hlp_driver;
    `uvm_component_utils(hlp_host_driver)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  class hlp_base_agent #(type DRV_T = hlp_driver, type SQR_T = hlp_sequencer,
                         type MON_T = hlp_monitor, type HOST_DRV_T = DRV_T) extends uvm_agent;
    bit   host_mode;
    DRV_T driver;
    SQR_T sequencer;
    MON_T monitor;
    `uvm_component_param_utils(hlp_base_agent#(DRV_T, SQR_T, MON_T, HOST_DRV_T))
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      monitor = MON_T::type_id::create("monitor", this);
      if (get_is_active() == UVM_ACTIVE) begin
        sequencer = SQR_T::type_id::create("sequencer", this);
        if (host_mode) driver = HOST_DRV_T::type_id::create("driver", this);
        else           driver = DRV_T::type_id::create("driver", this);
      end
    endfunction
    virtual function void connect_phase(uvm_phase phase);
      super.connect_phase(phase);
      if (get_is_active() == UVM_ACTIVE) driver.seq_item_port.connect(sequencer.seq_item_export);
    endfunction
  endclass

  // Parameters passed on by name to the base (lowRISC dv_reactive_agent).
  class hlp_mid_agent #(type DRV_T = hlp_driver, type SQR_T = hlp_rsp_sequencer,
                        type MON_T = hlp_monitor, type HOST_DRV_T = DRV_T)
    extends hlp_base_agent #(.DRV_T(DRV_T), .SQR_T(SQR_T), .MON_T(MON_T),
                             .HOST_DRV_T(HOST_DRV_T));
    `uvm_component_param_utils(hlp_mid_agent#(DRV_T, SQR_T, MON_T, HOST_DRV_T))
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void connect_phase(uvm_phase phase);
      super.connect_phase(phase);
      monitor.addr_ph_port.connect(sequencer.addr_ph_port.analysis_export);
    endfunction
  endclass

  // The specialization used by the env (`MON_T` left to its default).
  class hlp_kv_agent extends hlp_mid_agent #(.DRV_T(hlp_driver), .SQR_T(hlp_rsp_sequencer),
                                             .HOST_DRV_T(hlp_host_driver));
    `uvm_component_utils(hlp_kv_agent)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
  endclass

  // core-v-verif style env: everything in extern helpers, one of them calling another.
  class hlp_env extends uvm_env;
    hlp_env_cfg    cfg;
    hlp_env_cntxt  cntxt;
    hlp_agent      agent;
    hlp_wide_agent wide;
    hlp_kv_agent   kv;
    hlp_scoreboard sb;
    `uvm_component_utils(hlp_env)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    extern virtual function void build_phase(uvm_phase phase);
    extern virtual function void connect_phase(uvm_phase phase);
    extern virtual function void create_agents();
    extern virtual function void create_components();
    extern virtual function void connect_scoreboard();
  endclass

  function void hlp_env::build_phase(uvm_phase phase);
    super.build_phase(phase);
    void'(uvm_config_db#(hlp_env_cfg)::get(this, "", "cfg", cfg));
    cntxt = hlp_env_cntxt::type_id::create("cntxt", this);
    create_components();
  endfunction

  function void hlp_env::create_components();
    create_agents();
    if (cfg.has_scoreboard) sb = hlp_scoreboard::type_id::create("sb", this);
  endfunction

  function void hlp_env::create_agents();
    agent = hlp_agent::type_id::create("agent", this);
    wide  = hlp_wide_agent::type_id::create("wide", this);
    kv    = hlp_kv_agent::type_id::create("kv", this);
  endfunction

  function void hlp_env::connect_phase(uvm_phase phase);
    super.connect_phase(phase);
    this.connect_scoreboard();
  endfunction

  function void hlp_env::connect_scoreboard();
    if (cfg.has_scoreboard) agent.monitor.ap.connect(sb.req_fifo.analysis_export);
  endfunction

  // Same env with a second agent: overrides one helper and calls the base version.
  class hlp_big_env extends hlp_env;
    hlp_agent     agent2;
    hlp_sub_agent agent3;
    `uvm_component_utils(hlp_big_env)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void create_agents();
      super.create_agents();
      uvm_config_db#(uvm_active_passive_enum)::set(this, "agent2", "is_active", UVM_PASSIVE);
      agent2 = hlp_agent::type_id::create("agent2", this);
      uvm_config_db#(uvm_active_passive_enum)::set(this, "agent3", "is_active", UVM_PASSIVE);
      agent3 = hlp_sub_agent::type_id::create("agent3", this);
    endfunction
  endclass

  // T47: a create with a computed name written through a macro (env not used by the
  // tests: only its TbDb class shows it).
`define HLP_CREATE(h, T, idx) h = T::type_id::create($sformatf("%s_%0d", `"h`", idx), this);

  class hlp_macro_env extends uvm_env;
    hlp_agent extra;
    `uvm_component_utils(hlp_macro_env)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      `HLP_CREATE(extra, hlp_agent, 1)
    endfunction
  endclass

  // core-v-verif style base test: build_phase -> create_cfg/create_cntxt/create_env.
  class hlp_base_test extends uvm_test;
    hlp_env_cfg   env_cfg;
    hlp_env_cntxt env_cntxt;
    hlp_env       env;
    `uvm_component_utils(hlp_base_test)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    extern virtual function void build_phase(uvm_phase phase);
    extern virtual function void create_cfg();
    extern virtual function void create_cntxt();
    extern virtual function void create_env();
  endclass

  function void hlp_base_test::build_phase(uvm_phase phase);
    super.build_phase(phase);
    create_cfg();
    create_cntxt();
    create_env();
  endfunction

  function void hlp_base_test::create_cfg();
    env_cfg = hlp_env_cfg::type_id::create("env_cfg", this);
    uvm_config_db#(hlp_env_cfg)::set(this, "env", "cfg", env_cfg);
  endfunction

  function void hlp_base_test::create_cntxt();
    env_cntxt = hlp_env_cntxt::type_id::create("env_cntxt", this);
  endfunction

  function void hlp_base_test::create_env();
    env = hlp_env::type_id::create("env", this);
  endfunction

  // Derived test: overrides only create_env (the inherited build_phase calls it).
  class hlp_big_test extends hlp_base_test;
    hlp_big_env big_env;
    `uvm_component_utils(hlp_big_test)
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    virtual function void create_env();
      big_env = hlp_big_env::type_id::create("env", this);
      env = big_env;
    endfunction
  endclass
endpackage
