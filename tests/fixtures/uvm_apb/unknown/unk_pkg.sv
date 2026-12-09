// T33: constructs the extractor cannot resolve statically; each must be recorded as
// Unknown (with its text) instead of being dropped. Original code.
package unk_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"

  class unk_item extends uvm_sequence_item;
    `uvm_object_utils(unk_item)
    function new(string name = "unk_item");
      super.new(name);
    endfunction
  endclass

  class unk_comp #(int W = 4) extends uvm_component;
    `uvm_component_param_utils(unk_comp#(W))
    uvm_analysis_port #(unk_item) ap;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function uvm_analysis_port #(unk_item) get_ap();
      return ap;
    endfunction
    function void build_phase(uvm_phase phase);
      ap = new("ap", this);
    endfunction
  endclass

  class unk_env extends uvm_env;
    `uvm_component_utils(unk_env)
    string prefix = "c";
    string other = "unk_comp";
    unk_comp #(8) a;
    unk_comp #(8) b;
    unk_comp #(4) c[3];
    uvm_tlm_analysis_fifo #(unk_item) fifo;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function string pick();
      return "b";
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      // computed child names
      a = unk_comp#(8)::type_id::create({prefix, "_a"}, this);
      b = unk_comp#(8)::type_id::create(pick(), this);
      foreach (c[i]) c[i] = unk_comp#(4)::type_id::create($sformatf("c_%0d", i), this);
      fifo = new("fifo", this);
      // non-literal override
      set_type_override(other, "unk_comp");
      // not a kept config_db field
      uvm_config_db#(int)::set(this, "*", "depth", 3);
    endfunction
    function void connect_phase(uvm_phase phase);
      // connect on a function result
      a.get_ap().connect(fifo.analysis_export);
      b.ap.connect(fifo.analysis_export);
    endfunction
  endclass

  class unk_test extends uvm_test;
    `uvm_component_utils(unk_test)
    unk_env env;
    function new(string name, uvm_component parent);
      super.new(name, parent);
    endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      env = unk_env::type_id::create("env", this);
    endfunction
  endclass
endpackage
