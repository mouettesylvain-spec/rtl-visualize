`define ID(x) x
`define DRIVE(l, r) assign l = r;
`define TAIL tail_net
module refs_leaf (
  input  logic       clk,
  input  logic [3:0] d,
  input  logic       en = 1'b1,
  output logic [3:0] q,
  output logic       spare
);
  always_ff @(posedge clk) if (en) q <= d;
  assign spare = ^d;
endmodule

module refs_top (
  input  logic       clk,
  input  logic       rst_n,
  input  logic [3:0] a,
  input  logic       en,
  output logic [3:0] y,
  inout  wire        pad
);
  logic [3:0] w, state, mem [0:1];
  logic [1:0] idx;
  logic       from_inc, m0, m1, flag, seen;
  logic       `TAIL;
  logic [3:0] q1;
  logic       s1, lonely;
  wire        both = a[0] & en;
  `include "uses.svh"
  `DRIVE(m0, `ID(from_inc))
  assign m1 = `ID(m0);
  assign {w[3:2], w[1:0]} = {a[1:0], state[3:2]};
  assign idx = a[1:0];
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) state <= '0;
    else if (en) begin
      mem[idx] <= w;
      state <= a[idx] ? mem[0] : state + 4'd1;
    end
  end
  always_comb begin
    flag = 1'b0;
    case (state)
      a: flag = both;
      default: flag |= m1;
    endcase
  end
  always @(a, idx) seen = a[idx +: 2] != 0;
  initial $display("%b", seen);
  final $display("%b", flag);
  assert property (@(posedge clk) disable iff (!rst_n) en |-> m0);
  function automatic logic peek();
    return tail_net ^ pad;
  endfunction
  assign tail_net = peek();

  refs_leaf u0 (.clk(clk), .d(w), .q(y), .spare());
  refs_leaf u1 (.clk, .d({2'b00, idx}), .en(1'b0), .q(q1), .spare(s1));
  refs_leaf u2 (.*, .d(4'd0), .q(), .spare());
  ghost u3 (.in(flag), .out(), .both);
endmodule
