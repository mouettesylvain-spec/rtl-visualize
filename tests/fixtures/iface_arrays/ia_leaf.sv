// T48 fixture: a leaf module instantiated as an array.
module ia_leaf (
  input  logic       clk,
  input  logic [7:0] d,
  output logic [7:0] q
);
  always_ff @(posedge clk) q <= d;
endmodule
