module pg_cell #(parameter int W = 4, parameter bit INV = 1'b0) (
  input  logic         clk,
  input  logic [W-1:0] d,
  output logic [W-1:0] q
);
  if (INV) begin : g_inv
    always_ff @(posedge clk) q <= ~d;
  end else begin : g_buf
    always_ff @(posedge clk) q <= d;
  end
endmodule

module pg_row #(parameter int COLS = 2, parameter int W = 4) (
  input  logic         clk,
  input  logic [W-1:0] d,
  output logic [W-1:0] q
);
  logic [W-1:0] t [COLS+1];
  assign t[0] = d;
  for (genvar c = 0; c < COLS; c++) begin : col
    pg_cell #(.W(W), .INV(c % 2)) u_cell (.clk(clk), .d(t[c]), .q(t[c+1]));
  end
  assign q = t[COLS];
endmodule

module pg_grid #(parameter int ROWS = 2, parameter int COLS = 3, parameter int W = 4) (
  input  logic                clk,
  input  logic [W-1:0]        d,
  output logic [W-1:0]        q
);
  logic [W-1:0] r [ROWS+1];
  assign r[0] = d;
  for (genvar i = 0; i < ROWS; i++) begin : row
    if (i == 0) begin : first
      pg_row #(.COLS(COLS), .W(W)) u_row (.clk(clk), .d(r[i]), .q(r[i+1]));
    end else begin : rest
      for (genvar k = 0; k < 1; k++) begin : rep
        pg_row #(.COLS(COLS + 1), .W(W)) u_row (.clk(clk), .d(r[i]), .q(r[i+1]));
      end
    end
  end
  assign q = r[ROWS];
endmodule

module pg_top (
  input  logic        clk,
  input  logic [7:0]  a,
  output logic [7:0]  y,
  output logic [3:0]  z
);
  localparam int LP = 2;
  pg_grid #(.ROWS(LP), .COLS(2), .W(8)) u_grid (.clk(clk), .d(a), .q(y));
  pg_grid #(.ROWS(1), .COLS(1), .W(4)) u_small (.clk(clk), .d(a[3:0]), .q(z));
endmodule
