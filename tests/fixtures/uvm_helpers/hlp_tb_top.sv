// T43 fixture top: one interface, vif set for every agent, test named on the command line.
// T47: a core-v-verif style macro around a config_db set with a computed field name.
`define HLP_VIF_SET(name, idx) \
  uvm_config_db#(virtual hlp_if)::set(.cntxt(null), .inst_name("*"), \
                                      .field_name({`"name`", $sformatf("%0d", idx)}), \
                                      .value(bus));

module hlp_tb_top;
  import uvm_pkg::*;
  import hlp_pkg::*;
  logic clk = 1'b0;
  always #5 clk = ~clk;
  hlp_if bus (.clk(clk));
  hlp_dut dut (.bus(bus));
  initial begin
    uvm_config_db#(virtual hlp_if)::set(null, "uvm_test_top.env.*", "vif", bus);
    `HLP_VIF_SET(bus_vif, 0)
    run_test();
  end
endmodule
