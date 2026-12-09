// T43 fixture top: one interface, vif set for every agent, test named on the command line.
module hlp_tb_top;
  import uvm_pkg::*;
  import hlp_pkg::*;
  logic clk = 1'b0;
  always #5 clk = ~clk;
  hlp_if bus (.clk(clk));
  hlp_dut dut (.bus(bus));
  initial begin
    uvm_config_db#(virtual hlp_if)::set(null, "uvm_test_top.env.*", "vif", bus);
    run_test();
  end
endmodule
