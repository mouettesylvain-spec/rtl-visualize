// Constants around and above the 1024-bit elision limit (ADR-0010).
package wp;
  typedef enum logic [1299:0] { E_ZERO = 1300'h0, E_BIG = 1300'h123456789abcdef } big_e;
  typedef struct packed { logic [1499:0] hi; logic [3:0] lo; } wide_s;          // wide struct
  typedef struct { logic [1199:0] a; int n; logic [7:0] s; } loose_s;           // unpacked
  typedef struct packed { wide_s [1:0] two; } nest_s;
endpackage

module leaf #(
    parameter logic [2047:0] W = '0,
    parameter wp::wide_s S = '0,
    parameter wp::loose_s L = '{a: '0, n: 0, s: 0}
) (input logic clk, output logic [2047:0] o);
  assign o = W ^ 2048'(S);
endmodule

(* wide_attr = 1100'hfeed *)
module wide_top #(parameter logic [2047:0] TOPW = 2048'h1) (input logic clk);
  import wp::*;
  localparam logic [1023:0] AT_LIMIT   = '1;                 // 1024 bits: kept
  localparam logic [1024:0] OVER       = '1;                 // 1025 bits: elided
  localparam logic [2047:0] ONES       = '1;
  localparam logic [2047:0] ZERO       = '0;
  localparam logic [2047:0] ALL_X      = 'x;
  localparam logic [2047:0] ALL_Z      = 'z;
  localparam logic [1199:0] TOP_X      = {4'bx, 1196'h5};
  localparam logic [1199:0] TOP_Z      = {1'bz, 1199'h0};
  localparam logic [1199:0] LOW_X      = {1196'h5, 4'bx01z};
  localparam logic [1199:0] MIXED      = {600'hdead_beef, 8'b10xz01zx, 592'h77};
  localparam logic signed [1199:0] NEG = -1200'sd5;
  localparam logic signed [1199:0] POS = 1200'sd123456789;
  localparam logic signed [1099:0] MINV = {1'b1, 1099'h0};
  localparam logic signed [1099:0] SX  = 'x;
  localparam logic [1199:0] LIT        = 1200'hdead_beef_0123;
  localparam logic [1599:0] STR        = "a string literal long enough to exceed one thousand and twenty four bits once packed into an integer, repeated: abcdefgh";
  localparam string TEXT               = "not a literal: 2048'h1 and \"quoted\" '{x}";
  localparam wide_s S                  = '{hi: '1, lo: 4'd3};
  localparam nest_s N                  = '{two: '{S, '0}};
  localparam loose_s L                 = '{a: 1200'h42, n: 7, s: 8'hff};
  localparam logic [1099:0] ARR [3]    = '{'0, 1100'h5, '1};
  localparam logic [1099:0] MAT [2][2] = '{'{'1, '0}, '{1100'h9, 1100'hx}};
  localparam logic [3:0][511:0] PACKED = '1;
  localparam loose_s LARR [2]          = '{L, '{a: '1, n: -1, s: 0}};
  localparam logic [1099:0] QUEUE [$]  = '{1100'h1, 1100'h2};
  localparam logic [1099:0] EMPTYQ [$] = '{};
  localparam int AMAP [string]         = '{"a": 1, default: 2};
  localparam logic [1099:0] WMAP [int] = '{1: 1100'h3, 2: '1, default: '0};
  localparam logic [1099:0] WMAPND [int] = '{4: 1100'h3};

  big_e e = E_BIG;
  logic [2047:0] bus, bus2;
  logic [1:0] sel;
  wire [1024:0] w = OVER;
  assign sel = ARR[1][1:0];
  always_comb bus2 = clk ? ONES : (bus + 2048'h3) | TOPW;

  leaf #(.W(ONES), .S(S), .L(L)) u0 (.clk, .o(bus));
  leaf #(.W(2048'hc0ffee), .S('1)) u1 (.clk(clk), .o());
  for (genvar i = 0; i < 2; i++) begin : g
    leaf #(.W(ONES >> i)) u (.clk, .o());
  end

  specify
    specparam SP = 1100'h5;
  endspecify
endmodule
