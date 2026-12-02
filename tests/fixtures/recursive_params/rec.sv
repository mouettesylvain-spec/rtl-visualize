module rp_node #(parameter int DEPTH = 3, parameter int W = 8) (
  input  logic         clk,
  input  logic [W-1:0] d,
  output logic [W-1:0] q
);
  if (DEPTH == 0) begin : g_leaf
    always_ff @(posedge clk) q <= d;
  end else begin : g_rec
    logic [W-1:0] ql, qr;
    rp_node #(.DEPTH(DEPTH-1), .W(W)) u_l (.clk(clk), .d(d), .q(ql));
    rp_node #(.DEPTH(DEPTH-1), .W(W)) u_r (.clk(clk), .d(~d), .q(qr));
    assign q = ql ^ qr;
  end
endmodule

module rp_top (input logic clk, input logic [7:0] d, output logic [7:0] q);
  rp_node #(.DEPTH(3), .W(8)) u_tree (.clk(clk), .d(d), .q(q));
endmodule
