// T37 review fixture: pass-through DUT (one cycle).
module adv_dut (adv_if a, adv_if b);
  always_ff @(posedge a.clk) begin
    b.data  <= a.data;
    b.valid <= a.valid;
  end
endmodule
