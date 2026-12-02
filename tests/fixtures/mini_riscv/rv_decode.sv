module rv_decode
  import rv_pkg::*;
(
  input  word_t instr,
  output reg_t  rs1,
  output reg_t  rs2,
  output reg_t  rd,
  output word_t imm,
  output ctrl_t ctrl,
  output csr_addr_t csr_addr
);
  logic [6:0] opc;
  logic [2:0] f3;
  logic [6:0] f7;
  assign opc = instr[6:0];
  assign f3  = instr[14:12];
  assign f7  = instr[31:25];
  assign rd  = instr[11:7];
  assign rs1 = instr[19:15];
  assign rs2 = instr[24:20];
  assign csr_addr = instr[31:20];

  word_t imm_i, imm_s, imm_b, imm_u, imm_j;
  assign imm_i = {{20{instr[31]}}, instr[31:20]};
  assign imm_s = {{20{instr[31]}}, instr[31:25], instr[11:7]};
  assign imm_b = {{19{instr[31]}}, instr[31], instr[7], instr[30:25], instr[11:8], 1'b0};
  assign imm_u = {instr[31:12], 12'b0};
  assign imm_j = {{11{instr[31]}}, instr[31], instr[19:12], instr[20], instr[30:21], 1'b0};

  always_comb begin
    ctrl = '0;
    ctrl.mem_funct3 = f3;
    imm  = imm_i;
    case (opc)
      OPC_LUI:    begin imm = imm_u; ctrl.alu_op = ALU_PASSB; ctrl.use_imm = 1; ctrl.reg_wr = 1; end
      OPC_AUIPC:  begin imm = imm_u; ctrl.alu_op = ALU_ADD; ctrl.use_imm = 1; ctrl.use_pc = 1; ctrl.reg_wr = 1; end
      OPC_JAL:    begin imm = imm_j; ctrl.jal = 1; ctrl.reg_wr = 1; ctrl.alu_op = ALU_ADD; ctrl.use_imm = 1; ctrl.use_pc = 1; end
      OPC_JALR:   begin imm = imm_i; ctrl.jalr = 1; ctrl.reg_wr = 1; ctrl.alu_op = ALU_ADD; ctrl.use_imm = 1; end
      OPC_BRANCH: begin imm = imm_b; ctrl.branch = 1; ctrl.alu_op = ALU_SUB; end
      OPC_LOAD:   begin imm = imm_i; ctrl.mem_rd = 1; ctrl.reg_wr = 1; ctrl.alu_op = ALU_ADD; ctrl.use_imm = 1; end
      OPC_STORE:  begin imm = imm_s; ctrl.mem_wr = 1; ctrl.alu_op = ALU_ADD; ctrl.use_imm = 1; end
      OPC_OPIMM: begin
        ctrl.use_imm = 1; ctrl.reg_wr = 1;
        case (f3)
          3'b000: ctrl.alu_op = ALU_ADD;
          3'b001: ctrl.alu_op = ALU_SLL;
          3'b010: ctrl.alu_op = ALU_SLT;
          3'b011: ctrl.alu_op = ALU_SLTU;
          3'b100: ctrl.alu_op = ALU_XOR;
          3'b101: ctrl.alu_op = f7[5] ? ALU_SRA : ALU_SRL;
          3'b110: ctrl.alu_op = ALU_OR;
          3'b111: ctrl.alu_op = ALU_AND;
        endcase
      end
      OPC_OP: begin
        ctrl.reg_wr = 1;
        case (f3)
          3'b000: ctrl.alu_op = f7[5] ? ALU_SUB : ALU_ADD;
          3'b001: ctrl.alu_op = ALU_SLL;
          3'b010: ctrl.alu_op = ALU_SLT;
          3'b011: ctrl.alu_op = ALU_SLTU;
          3'b100: ctrl.alu_op = ALU_XOR;
          3'b101: ctrl.alu_op = f7[5] ? ALU_SRA : ALU_SRL;
          3'b110: ctrl.alu_op = ALU_OR;
          3'b111: ctrl.alu_op = ALU_AND;
        endcase
      end
      OPC_SYSTEM: begin
        ctrl.reg_wr  = (f3 != 3'b000);
        ctrl.csr_imm = f3[2];
        case (f3[1:0])
          2'b01:   ctrl.csr_op = CSR_RW;
          2'b10:   ctrl.csr_op = CSR_RS;
          2'b11:   ctrl.csr_op = CSR_RC;
          default: ctrl.csr_op = CSR_NONE;
        endcase
      end
      OPC_CUSTOM0: begin
        ctrl.is_ext = 1; ctrl.alu_op = ALU_EXT; ctrl.reg_wr = 1;
      end
      default: ctrl.illegal = 1;
    endcase
  end
endmodule
