// 32x32 register file, 2 async read ports, 1 write port, write-through bypass.
module rv_regfile
  import rv_pkg::*;
(
  input  logic  clk,
  input  logic  rst_n,
  input  reg_t  raddr1,
  input  reg_t  raddr2,
  output word_t rdata1,
  output word_t rdata2,
  input  logic  we,
  input  reg_t  waddr,
  input  word_t wdata
);
  word_t regs [32];

  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      for (int i = 0; i < 32; i++) regs[i] <= '0;
    end else if (we && waddr != 5'd0) begin
      regs[waddr] <= wdata;
    end
  end

  always_comb begin
    rdata1 = (raddr1 == 5'd0) ? '0 : regs[raddr1];
    rdata2 = (raddr2 == 5'd0) ? '0 : regs[raddr2];
    if (we && waddr != 5'd0) begin
      if (waddr == raddr1) rdata1 = wdata;
      if (waddr == raddr2) rdata2 = wdata;
    end
  end
endmodule
