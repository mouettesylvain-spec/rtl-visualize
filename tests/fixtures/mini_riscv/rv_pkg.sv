package rv_pkg;
  localparam int XLEN = 32;
  typedef logic [XLEN-1:0] word_t;
  typedef logic [4:0]      reg_t;
  typedef logic [11:0]     csr_addr_t;

  typedef enum logic [3:0] {
    ALU_ADD, ALU_SUB, ALU_SLL, ALU_SLT, ALU_SLTU, ALU_XOR, ALU_SRL, ALU_SRA,
    ALU_OR, ALU_AND, ALU_PASSB, ALU_EXT
  } alu_op_e;

  typedef enum logic [1:0] { CSR_NONE, CSR_RW, CSR_RS, CSR_RC } csr_op_e;

  // decoded control word travelling down the pipeline
  typedef struct packed {
    alu_op_e  alu_op;
    logic     use_imm;
    logic     use_pc;
    logic     mem_rd;
    logic     mem_wr;
    logic [2:0] mem_funct3;
    logic     reg_wr;
    logic     branch;
    logic     jal;
    logic     jalr;
    csr_op_e  csr_op;
    logic     csr_imm;
    logic     is_ext;
    logic     illegal;
  } ctrl_t;

  // custom-extension request / response (own struct interface)
  typedef struct packed {
    logic        valid;
    logic [2:0]  funct3;
    logic [6:0]  funct7;
    word_t       rs1;
    word_t       rs2;
  } ext_req_t;

  typedef struct packed {
    logic        ready;
    logic        busy;
    word_t       rd;
  } ext_rsp_t;

  typedef struct packed {
    word_t pc;
    word_t instr;
    logic  valid;
  } if_id_t;

  typedef struct packed {
    word_t pc;
    word_t rs1_v;
    word_t rs2_v;
    word_t imm;
    reg_t  rs1, rs2, rd;
    ctrl_t ctrl;
    logic  valid;
  } id_ex_t;

  typedef struct packed {
    word_t alu_y;
    word_t rs2_v;
    word_t pc4;
    reg_t  rd;
    ctrl_t ctrl;
    logic  valid;
  } ex_mem_t;

  typedef struct packed {
    word_t wdata;
    reg_t  rd;
    logic  reg_wr;
    logic  valid;
  } mem_wb_t;

  localparam logic [6:0] OPC_LUI    = 7'b0110111;
  localparam logic [6:0] OPC_AUIPC  = 7'b0010111;
  localparam logic [6:0] OPC_JAL    = 7'b1101111;
  localparam logic [6:0] OPC_JALR   = 7'b1100111;
  localparam logic [6:0] OPC_BRANCH = 7'b1100011;
  localparam logic [6:0] OPC_LOAD   = 7'b0000011;
  localparam logic [6:0] OPC_STORE  = 7'b0100011;
  localparam logic [6:0] OPC_OPIMM  = 7'b0010011;
  localparam logic [6:0] OPC_OP     = 7'b0110011;
  localparam logic [6:0] OPC_SYSTEM = 7'b1110011;
  localparam logic [6:0] OPC_CUSTOM0 = 7'b0001011;

  localparam csr_addr_t CSR_MSTATUS = 12'h300;
  localparam csr_addr_t CSR_MTVEC   = 12'h305;
  localparam csr_addr_t CSR_MEPC    = 12'h341;
  localparam csr_addr_t CSR_MCAUSE  = 12'h342;
  localparam csr_addr_t CSR_MCYCLE  = 12'hB00;
  localparam csr_addr_t CSR_MINSTRET = 12'hB02;
endpackage
