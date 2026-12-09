// T37 review fixture top: two interfaces, vifs set with null and uvm_root::get() contexts.
module adv_tb_top;
  import uvm_pkg::*;
  import adv_pkg::*;
  logic clk = 1'b0;
  always #5 clk = ~clk;
  adv_if if_in (.clk(clk));
  adv_if if_out (.clk(clk));
  adv_dut dut (.a(if_in), .b(if_out));
  initial begin
    uvm_config_db#(virtual adv_if)::set(null, "uvm_test_top.env.sub_in.*", "vif", if_in);
    uvm_config_db#(virtual adv_if)::set(uvm_root::get(), "uvm_test_top.env.sub_out.*", "vif", if_out);
    uvm_config_db#(virtual adv_if)::set(null, "uvm_test_top.env.lane_*", "vif", if_in);
    run_test();
  end
endmodule
