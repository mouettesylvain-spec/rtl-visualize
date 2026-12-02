package ps_pkg;
  typedef enum logic [1:0] { OP_NOP = 2'd0, OP_ADD = 2'd1, OP_SUB = 2'd2, OP_XOR = 2'd3 } op_e;
  typedef struct packed {
    op_e         op;
    logic [7:0]  a;
    logic [7:0]  b;
    logic        valid;
  } req_t;
  typedef struct packed {
    logic [8:0]  res;
    logic        err;
  } rsp_t;
  typedef logic [3:0] nib_t;
  localparam int DEPTH = 4;
endpackage
