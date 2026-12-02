// Custom-extension unit `ext_custom` (opcode custom-0). Has its own struct interface:
// ext_req_t in, ext_rsp_t out. Funct3 selects: 0 popcount, 1 bit-reverse,
// 2 saturating add, 3 multi-cycle MAC (accumulates rs1*rs2 over 2 cycles).
module ext_custom
  import rv_pkg::*;
(
  input  logic     clk,
  input  logic     rst_n,
  input  ext_req_t req,
  output ext_rsp_t rsp
);
  word_t  popcnt, brev, sat_sum, comb_rd;
  logic [XLEN:0] wide_sum;
  always_comb begin
    popcnt = '0;
    for (int i = 0; i < XLEN; i++) popcnt = popcnt + {{(XLEN-1){1'b0}}, req.rs1[i]};
    for (int i = 0; i < XLEN; i++) brev[i] = req.rs1[XLEN-1-i];
    wide_sum = {1'b0, req.rs1} + {1'b0, req.rs2};
    sat_sum  = wide_sum[XLEN] ? '1 : wide_sum[XLEN-1:0];
  end

  typedef enum logic [1:0] { S_IDLE, S_MUL, S_DONE } st_e;
  st_e   st;
  word_t acc;
  logic [63:0] prod;

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      st <= S_IDLE; acc <= '0; prod <= '0;
    end else begin
      case (st)
        S_IDLE: if (req.valid && req.funct3 == 3'd3) begin
          prod <= req.rs1 * req.rs2;
          st   <= S_MUL;
        end
        S_MUL:  begin acc <= acc + prod[XLEN-1:0]; st <= S_DONE; end
        S_DONE: st <= S_IDLE;
        default: st <= S_IDLE;
      endcase
    end
  end

  always_comb begin
    case (req.funct3)
      3'd0:    comb_rd = popcnt;
      3'd1:    comb_rd = brev;
      3'd2:    comb_rd = sat_sum;
      3'd3:    comb_rd = acc;
      default: comb_rd = '0;
    endcase
    rsp.rd    = comb_rd;
    rsp.busy  = (st != S_IDLE) || (req.valid && req.funct3 == 3'd3);
    rsp.ready = (req.funct3 != 3'd3) || (st == S_DONE);
  end
endmodule
