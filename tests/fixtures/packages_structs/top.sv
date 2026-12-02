module ps_alu (
  input  logic          clk,
  input  ps_pkg::req_t  req,
  output ps_pkg::rsp_t  rsp
);
  import ps_pkg::*;
  always_ff @(posedge clk) begin
    rsp.err <= 1'b0;
    case (req.op)
      OP_ADD:  rsp.res <= {1'b0, req.a} + {1'b0, req.b};
      OP_SUB:  rsp.res <= {1'b0, req.a} - {1'b0, req.b};
      OP_XOR:  rsp.res <= {1'b0, req.a ^ req.b};
      default: rsp.res <= '0;
    endcase
  end
endmodule

module ps_top
  import ps_pkg::*;
(
  input  logic        clk,
  input  req_t        req_i,
  input  op_e         mode_i,
  output rsp_t        rsp_o,
  output nib_t        nibs_o [DEPTH]
);
  req_t        req_q [DEPTH];
  rsp_t        rsp_w;
  op_e         cur_op;
  nib_t        nibs [DEPTH];
  logic [7:0]  mem [DEPTH][2];

  assign cur_op = mode_i;
  always_ff @(posedge clk) begin
    req_q[0] <= req_i;
    for (int i = 1; i < DEPTH; i++) req_q[i] <= req_q[i-1];
  end
  ps_alu u_alu (.clk(clk), .req(req_q[DEPTH-1]), .rsp(rsp_w));
  assign rsp_o = rsp_w;
  for (genvar g = 0; g < DEPTH; g++) begin : gn
    assign nibs[g] = req_q[g].a[3:0];
    assign mem[g][0] = req_q[g].a;
    assign mem[g][1] = req_q[g].b;
  end
  assign nibs_o = nibs;
endmodule
