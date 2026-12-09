// UVM testbench top: clock/reset, interface, DUT, config_db handoff, run_test().
module tb_top;
  import uvm_pkg::*;
  import apb_pkg::*;
  logic pclk = 1'b0;
  logic presetn = 1'b0;
  always #5 pclk = ~pclk;
  apb_if bus (.pclk(pclk), .presetn(presetn));
  apb_slave dut (.bus(bus));
  initial begin
    uvm_config_db#(virtual apb_if)::set(null, "uvm_test_top.env.*", "vif", bus);
    #20 presetn = 1'b1;
  end
  initial run_test();
endmodule
