module rv_alu
  import rv_pkg::*;
(
  input  alu_op_e op,
  input  word_t   a,
  input  word_t   b,
  input  word_t   ext_y,
  output word_t   y,
  output logic    zero,
  output logic    lt,
  output logic    ltu
);
  logic [4:0] shamt;
  assign shamt = b[4:0];
  assign zero = (a == b);
  assign lt   = ($signed(a) < $signed(b));
  assign ltu  = (a < b);

  always_comb begin
    unique case (op)
      ALU_ADD:   y = a + b;
      ALU_SUB:   y = a - b;
      ALU_SLL:   y = a << shamt;
      ALU_SLT:   y = {{(XLEN-1){1'b0}}, lt};
      ALU_SLTU:  y = {{(XLEN-1){1'b0}}, ltu};
      ALU_XOR:   y = a ^ b;
      ALU_SRL:   y = a >> shamt;
      ALU_SRA:   y = $signed(a) >>> shamt;
      ALU_OR:    y = a | b;
      ALU_AND:   y = a & b;
      ALU_PASSB: y = b;
      ALU_EXT:   y = ext_y;
      default:   y = '0;
    endcase
  end
endmodule
