// Minimal machine-mode CSR unit with trap entry/return and counters.
module rv_csr
  import rv_pkg::*;
(
  input  logic      clk,
  input  logic      rst_n,
  // access port
  input  csr_op_e   op,
  input  csr_addr_t addr,
  input  word_t     wdata,
  output word_t     rdata,
  // trap interface
  input  logic      trap_valid,
  input  word_t     trap_pc,
  input  word_t     trap_cause,
  input  logic      mret,
  output word_t     mtvec_o,
  output word_t     mepc_o,
  output logic      mie_o,
  // counters
  input  logic      instret_pulse,
  input  logic      irq_ext,
  output logic      irq_pending
);
  word_t mstatus, mtvec, mepc, mcause, mie_r, mip;
  logic [63:0] mcycle, minstret;

  always_comb begin
    case (addr)
      CSR_MSTATUS:  rdata = mstatus;
      CSR_MTVEC:    rdata = mtvec;
      CSR_MEPC:     rdata = mepc;
      CSR_MCAUSE:   rdata = mcause;
      CSR_MCYCLE:   rdata = mcycle[31:0];
      CSR_MINSTRET: rdata = minstret[31:0];
      12'h304:      rdata = mie_r;
      12'h344:      rdata = mip;
      default:      rdata = '0;
    endcase
  end

  word_t wval;
  always_comb begin
    case (op)
      CSR_RW:  wval = wdata;
      CSR_RS:  wval = rdata | wdata;
      CSR_RC:  wval = rdata & ~wdata;
      default: wval = rdata;
    endcase
  end

  assign mip = {20'b0, irq_ext, 11'b0};
  assign irq_pending = mstatus[3] & |(mip & mie_r);
  assign mtvec_o = mtvec;
  assign mepc_o  = mepc;
  assign mie_o   = mstatus[3];

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      mstatus <= '0; mtvec <= '0; mepc <= '0; mcause <= '0; mie_r <= '0;
      mcycle <= '0; minstret <= '0;
    end else begin
      mcycle <= mcycle + 64'd1;
      if (instret_pulse) minstret <= minstret + 64'd1;
      if (trap_valid) begin
        mepc    <= trap_pc;
        mcause  <= trap_cause;
        mstatus[7] <= mstatus[3];
        mstatus[3] <= 1'b0;
      end else if (mret) begin
        mstatus[3] <= mstatus[7];
        mstatus[7] <= 1'b1;
      end else if (op != CSR_NONE) begin
        case (addr)
          CSR_MSTATUS: mstatus <= wval;
          CSR_MTVEC:   mtvec   <= wval;
          CSR_MEPC:    mepc    <= wval;
          CSR_MCAUSE:  mcause  <= wval;
          12'h304:     mie_r   <= wval;
          default: ;
        endcase
      end
    end
  end
endmodule
