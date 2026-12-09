// T43 fixture: grants every request one cycle later.
module hlp_dut (hlp_if bus);
  always_ff @(posedge bus.clk) bus.gnt <= bus.req;
endmodule
