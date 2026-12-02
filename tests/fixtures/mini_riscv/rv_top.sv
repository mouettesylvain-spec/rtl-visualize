// SoC top: core + simple ROM/RAM + APB bus with timer and GPIO. clk/rst_n fan out to everything.
module rv_top
  import rv_pkg::*;
(
  input  logic       clk,
  input  logic       rst_n,
  output logic [7:0] gpio_o,
  output logic       halted
);
  word_t imem_addr, imem_rdata;
  logic  dmem_valid, dmem_write, dmem_ready, irq_timer;
  word_t dmem_addr, dmem_wdata, dmem_rdata;

  // tiny ROM (256 words)
  word_t rom [256];
  assign imem_rdata = rom[imem_addr[9:2]];
  initial for (int i = 0; i < 256; i++) rom[i] = 32'h0000_0013; // nop

  rv_core u_core (
    .clk(clk), .rst_n(rst_n),
    .imem_addr(imem_addr), .imem_rdata(imem_rdata),
    .dmem_valid(dmem_valid), .dmem_write(dmem_write), .dmem_addr(dmem_addr),
    .dmem_wdata(dmem_wdata), .dmem_ready(dmem_ready), .dmem_rdata(dmem_rdata),
    .irq_ext(irq_timer));

  // data RAM at 0x2000_0000, APB window below 0x2000_0000
  logic is_ram, is_apb;
  assign is_ram = dmem_addr[31:28] == 4'h2;
  assign is_apb = ~is_ram;
  word_t ram [256];
  word_t ram_rdata;
  always_ff @(posedge clk) begin
    if (dmem_valid && dmem_write && is_ram) ram[dmem_addr[9:2]] <= dmem_wdata;
    ram_rdata <= ram[dmem_addr[9:2]];
  end

  // APB: bridge -> xbar -> {timer, gpio}
  logic        apb_psel, apb_penable, apb_pwrite, apb_pready, apb_pslverr;
  logic [31:0] apb_paddr, apb_pwdata, apb_prdata;
  logic        t0_psel, t0_penable, t0_pwrite, t0_pready;
  logic [31:0] t0_paddr, t0_pwdata, t0_prdata;
  logic        t1_psel, t1_penable, t1_pwrite, t1_pready;
  logic [31:0] t1_paddr, t1_pwdata, t1_prdata;
  logic        apb_ready;
  word_t       apb_rdata;

  rv_apb_bridge u_bridge (
    .clk(clk), .rst_n(rst_n),
    .req_valid(dmem_valid & is_apb), .req_write(dmem_write), .req_addr(dmem_addr),
    .req_wdata(dmem_wdata), .req_ready(apb_ready), .req_rdata(apb_rdata),
    .apb_psel(apb_psel), .apb_penable(apb_penable), .apb_pwrite(apb_pwrite),
    .apb_paddr(apb_paddr), .apb_pwdata(apb_pwdata),
    .apb_pready(apb_pready), .apb_prdata(apb_prdata), .apb_pslverr(apb_pslverr));

  rv_apb_xbar u_xbar (
    .clk(clk), .rst_n(rst_n),
    .m_psel(apb_psel), .m_penable(apb_penable), .m_pwrite(apb_pwrite),
    .m_paddr(apb_paddr), .m_pwdata(apb_pwdata),
    .m_pready(apb_pready), .m_prdata(apb_prdata), .m_pslverr(apb_pslverr),
    .t0_psel(t0_psel), .t0_penable(t0_penable), .t0_pwrite(t0_pwrite),
    .t0_paddr(t0_paddr), .t0_pwdata(t0_pwdata), .t0_pready(t0_pready), .t0_prdata(t0_prdata),
    .t1_psel(t1_psel), .t1_penable(t1_penable), .t1_pwrite(t1_pwrite),
    .t1_paddr(t1_paddr), .t1_pwdata(t1_pwdata), .t1_pready(t1_pready), .t1_prdata(t1_prdata));

  rv_apb_timer u_timer (
    .pclk(clk), .presetn(rst_n),
    .s_psel(t0_psel), .s_penable(t0_penable), .s_pwrite(t0_pwrite),
    .s_paddr(t0_paddr), .s_pwdata(t0_pwdata), .s_pready(t0_pready), .s_prdata(t0_prdata),
    .irq(irq_timer));

  rv_apb_gpio #(.N(8)) u_gpio (
    .pclk(clk), .presetn(rst_n),
    .s_psel(t1_psel), .s_penable(t1_penable), .s_pwrite(t1_pwrite),
    .s_paddr(t1_paddr), .s_pwdata(t1_pwdata), .s_pready(t1_pready), .s_prdata(t1_prdata),
    .gpio_o(gpio_o));

  assign dmem_ready = is_ram ? 1'b1 : apb_ready;
  assign dmem_rdata = is_ram ? ram_rdata : apb_rdata;
  assign halted = apb_pslverr;
endmodule
