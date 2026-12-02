module leaf #(parameter int W = 8) (input logic clk, input logic [W-1:0] d, output logic [W-1:0] q);
  always_ff @(posedge clk) q <= d;
endmodule
module mid #(parameter int N = 2, parameter int W = 8) (input logic clk, input logic [W-1:0] din, output logic [W-1:0] dout);
  logic [W-1:0] s [N+1];
  assign s[0] = din;
  for (genvar i = 0; i < N; i++) begin : g
    leaf #(.W(W)) u (.clk(clk), .d(s[i]), .q(s[i+1]));
  end
  assign dout = s[N];
endmodule
module top (input logic clk, input logic [15:0] a, output logic [15:0] y);
  mid #(.N(3), .W(16)) u_mid (.clk(clk), .din(a), .dout(y));
endmodule
