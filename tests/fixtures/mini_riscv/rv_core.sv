// 5-stage in-order pipeline: IF -> ID -> EX -> MEM -> WB.
module rv_core
  import rv_pkg::*;
(
  input  logic  clk,
  input  logic  rst_n,
  // instruction memory
  output word_t imem_addr,
  input  word_t imem_rdata,
  // data port (to APB bridge / RAM)
  output logic  dmem_valid,
  output logic  dmem_write,
  output word_t dmem_addr,
  output word_t dmem_wdata,
  input  logic  dmem_ready,
  input  word_t dmem_rdata,
  input  logic  irq_ext
);
  // ---------------- IF ----------------
  word_t pc, pc_next, pc4;
  logic  stall, flush, redirect;
  word_t redirect_pc;
  if_id_t  if_id_d, if_id_q;
  id_ex_t  id_ex_d, id_ex_q;
  ex_mem_t ex_mem_d, ex_mem_q;
  mem_wb_t mem_wb_d, mem_wb_q;

  assign pc4 = pc + 32'd4;
  assign pc_next = redirect ? redirect_pc : pc4;
  assign imem_addr = pc;

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) pc <= 32'h0000_0000;
    else if (!stall) pc <= pc_next;
  end

  assign if_id_d = '{pc: pc, instr: imem_rdata, valid: 1'b1};
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n || flush) if_id_q <= '0;
    else if (!stall)     if_id_q <= if_id_d;
  end

  // ---------------- ID ----------------
  reg_t dec_rs1, dec_rs2, dec_rd;
  word_t dec_imm, rf_rd1, rf_rd2;
  ctrl_t dec_ctrl;
  csr_addr_t dec_csr_addr;
  mem_wb_t wb_w;

  rv_decode u_dec (
    .instr(if_id_q.instr), .rs1(dec_rs1), .rs2(dec_rs2), .rd(dec_rd),
    .imm(dec_imm), .ctrl(dec_ctrl), .csr_addr(dec_csr_addr));

  rv_regfile u_rf (
    .clk(clk), .rst_n(rst_n),
    .raddr1(dec_rs1), .raddr2(dec_rs2), .rdata1(rf_rd1), .rdata2(rf_rd2),
    .we(wb_w.reg_wr & wb_w.valid), .waddr(wb_w.rd), .wdata(wb_w.wdata));

  // load-use hazard
  logic load_use;
  assign load_use = id_ex_q.valid && id_ex_q.ctrl.mem_rd && id_ex_q.rd != 5'd0 &&
                    (id_ex_q.rd == dec_rs1 || id_ex_q.rd == dec_rs2);
  logic mem_stall;
  assign mem_stall = ex_mem_q.valid && (ex_mem_q.ctrl.mem_rd || ex_mem_q.ctrl.mem_wr) && !dmem_ready;
  logic ext_stall;
  assign stall = load_use | mem_stall | ext_stall;

  assign id_ex_d = '{
    pc: if_id_q.pc, rs1_v: rf_rd1, rs2_v: rf_rd2, imm: dec_imm,
    rs1: dec_rs1, rs2: dec_rs2, rd: dec_rd, ctrl: dec_ctrl,
    valid: if_id_q.valid & ~load_use };
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n || flush || load_use) id_ex_q <= '0;
    else if (!mem_stall && !ext_stall) id_ex_q <= id_ex_d;
  end

  // ---------------- EX ----------------
  word_t fwd_a, fwd_b, alu_a, alu_b, alu_y, ext_y;
  logic  alu_zero, alu_lt, alu_ltu;

  // forwarding from MEM and WB
  always_comb begin
    fwd_a = id_ex_q.rs1_v;
    fwd_b = id_ex_q.rs2_v;
    if (mem_wb_q.valid && mem_wb_q.reg_wr && mem_wb_q.rd != 0) begin
      if (mem_wb_q.rd == id_ex_q.rs1) fwd_a = mem_wb_q.wdata;
      if (mem_wb_q.rd == id_ex_q.rs2) fwd_b = mem_wb_q.wdata;
    end
    if (ex_mem_q.valid && ex_mem_q.ctrl.reg_wr && !ex_mem_q.ctrl.mem_rd && ex_mem_q.rd != 0) begin
      if (ex_mem_q.rd == id_ex_q.rs1) fwd_a = ex_mem_q.alu_y;
      if (ex_mem_q.rd == id_ex_q.rs2) fwd_b = ex_mem_q.alu_y;
    end
  end
  assign alu_a = id_ex_q.ctrl.use_pc  ? id_ex_q.pc  : fwd_a;
  assign alu_b = id_ex_q.ctrl.use_imm ? id_ex_q.imm : fwd_b;

  // custom extension unit
  ext_req_t ext_req;
  ext_rsp_t ext_rsp;
  assign ext_req = '{valid: id_ex_q.valid & id_ex_q.ctrl.is_ext, funct3: id_ex_q.ctrl.mem_funct3,
                     funct7: id_ex_q.imm[11:5], rs1: fwd_a, rs2: fwd_b};
  ext_custom u_ext (.clk(clk), .rst_n(rst_n), .req(ext_req), .rsp(ext_rsp));
  assign ext_y = ext_rsp.rd;
  assign ext_stall = ext_req.valid & ~ext_rsp.ready;

  rv_alu u_alu (
    .op(id_ex_q.ctrl.alu_op), .a(alu_a), .b(alu_b), .ext_y(ext_y),
    .y(alu_y), .zero(alu_zero), .lt(alu_lt), .ltu(alu_ltu));

  // branch resolution (compare on forwarded operands)
  logic br_taken;
  always_comb begin
    case (id_ex_q.ctrl.mem_funct3)
      3'b000:  br_taken = (fwd_a == fwd_b);
      3'b001:  br_taken = (fwd_a != fwd_b);
      3'b100:  br_taken = ($signed(fwd_a) <  $signed(fwd_b));
      3'b101:  br_taken = ($signed(fwd_a) >= $signed(fwd_b));
      3'b110:  br_taken = (fwd_a <  fwd_b);
      3'b111:  br_taken = (fwd_a >= fwd_b);
      default: br_taken = 1'b0;
    endcase
  end

  // CSR access in EX
  word_t csr_rdata, csr_wdata, csr_mtvec, csr_mepc;
  logic  csr_mie, csr_irq;
  logic  trap;
  assign csr_wdata = id_ex_q.ctrl.csr_imm ? {27'b0, id_ex_q.rs1} : fwd_a;
  assign trap = id_ex_q.valid & (id_ex_q.ctrl.illegal | csr_irq);
  rv_csr u_csr (
    .clk(clk), .rst_n(rst_n),
    .op(id_ex_q.valid ? id_ex_q.ctrl.csr_op : CSR_NONE), .addr(id_ex_q.imm[11:0]),
    .wdata(csr_wdata), .rdata(csr_rdata),
    .trap_valid(trap), .trap_pc(id_ex_q.pc),
    .trap_cause(csr_irq ? 32'h8000_000b : 32'd2), .mret(1'b0),
    .mtvec_o(csr_mtvec), .mepc_o(csr_mepc), .mie_o(csr_mie),
    .instret_pulse(mem_wb_q.valid), .irq_ext(irq_ext), .irq_pending(csr_irq));

  assign redirect = id_ex_q.valid & ((id_ex_q.ctrl.branch & br_taken) | id_ex_q.ctrl.jal | id_ex_q.ctrl.jalr | trap);
  assign redirect_pc = trap ? csr_mtvec :
                       id_ex_q.ctrl.jalr ? (alu_y & ~32'd1) :
                       (id_ex_q.pc + id_ex_q.imm);
  assign flush = redirect;

  assign ex_mem_d = '{
    alu_y: (id_ex_q.ctrl.csr_op != CSR_NONE) ? csr_rdata : alu_y,
    rs2_v: fwd_b, pc4: id_ex_q.pc + 32'd4, rd: id_ex_q.rd, ctrl: id_ex_q.ctrl,
    valid: id_ex_q.valid & ~ext_stall };
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) ex_mem_q <= '0;
    else if (!mem_stall) ex_mem_q <= ex_mem_d;
  end

  // ---------------- MEM ----------------
  assign dmem_valid = ex_mem_q.valid & (ex_mem_q.ctrl.mem_rd | ex_mem_q.ctrl.mem_wr);
  assign dmem_write = ex_mem_q.ctrl.mem_wr;
  assign dmem_addr  = ex_mem_q.alu_y;
  assign dmem_wdata = ex_mem_q.rs2_v;

  word_t load_val;
  always_comb begin
    case (ex_mem_q.ctrl.mem_funct3)
      3'b000:  load_val = {{24{dmem_rdata[7]}},  dmem_rdata[7:0]};
      3'b001:  load_val = {{16{dmem_rdata[15]}}, dmem_rdata[15:0]};
      3'b100:  load_val = {24'b0, dmem_rdata[7:0]};
      3'b101:  load_val = {16'b0, dmem_rdata[15:0]};
      default: load_val = dmem_rdata;
    endcase
  end

  assign mem_wb_d = '{
    wdata: ex_mem_q.ctrl.mem_rd ? load_val :
           (ex_mem_q.ctrl.jal | ex_mem_q.ctrl.jalr) ? ex_mem_q.pc4 : ex_mem_q.alu_y,
    rd: ex_mem_q.rd, reg_wr: ex_mem_q.ctrl.reg_wr, valid: ex_mem_q.valid & ~mem_stall };
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) mem_wb_q <= '0;
    else        mem_wb_q <= mem_wb_d;
  end

  // ---------------- WB ----------------
  assign wb_w = mem_wb_q;
endmodule
