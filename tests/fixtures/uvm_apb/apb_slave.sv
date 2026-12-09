// Tiny APB slave: 4 x 32-bit registers, zero wait states.
module apb_slave (apb_if bus);
  logic [31:0] regs [4];
  assign bus.pready = 1'b1;
  assign bus.prdata = regs[bus.paddr[3:2]];
  always_ff @(posedge bus.pclk or negedge bus.presetn) begin
    if (!bus.presetn) begin
      for (int i = 0; i < 4; i++) regs[i] <= '0;
    end else if (bus.psel && bus.penable && bus.pwrite) begin
      regs[bus.paddr[3:2]] <= bus.pwdata;
    end
  end
endmodule
