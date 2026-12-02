// APB bridge from core data port to a 2-slave APB bus (prefix-named bundles).
module rv_apb_bridge
  import rv_pkg::*;
(
  input  logic        clk,
  input  logic        rst_n,
  // core side
  input  logic        req_valid,
  input  logic        req_write,
  input  word_t       req_addr,
  input  word_t       req_wdata,
  output logic        req_ready,
  output word_t       req_rdata,
  // APB master bundle, prefix apb_
  output logic        apb_psel,
  output logic        apb_penable,
  output logic        apb_pwrite,
  output logic [31:0] apb_paddr,
  output logic [31:0] apb_pwdata,
  input  logic        apb_pready,
  input  logic [31:0] apb_prdata,
  input  logic        apb_pslverr
);
  typedef enum logic [1:0] { A_IDLE, A_SETUP, A_ACCESS } a_e;
  a_e st;
  always_ff @(posedge clk or negedge rst_n) begin
    if (!rst_n) begin
      st <= A_IDLE; apb_psel <= 0; apb_penable <= 0; apb_pwrite <= 0;
      apb_paddr <= '0; apb_pwdata <= '0; req_rdata <= '0;
    end else begin
      case (st)
        A_IDLE: if (req_valid) begin
          apb_psel <= 1; apb_pwrite <= req_write; apb_paddr <= req_addr; apb_pwdata <= req_wdata;
          st <= A_SETUP;
        end
        A_SETUP:  begin apb_penable <= 1; st <= A_ACCESS; end
        A_ACCESS: if (apb_pready) begin
          apb_psel <= 0; apb_penable <= 0; req_rdata <= apb_prdata; st <= A_IDLE;
        end
        default: st <= A_IDLE;
      endcase
    end
  end
  assign req_ready = (st == A_ACCESS) && apb_pready;
endmodule

// Address decoder / mux for two slaves (timer at 0x0, gpio at 0x1000).
module rv_apb_xbar (
  input  logic        clk,
  input  logic        rst_n,
  input  logic        m_psel,
  input  logic        m_penable,
  input  logic        m_pwrite,
  input  logic [31:0] m_paddr,
  input  logic [31:0] m_pwdata,
  output logic        m_pready,
  output logic [31:0] m_prdata,
  output logic        m_pslverr,
  output logic        t0_psel,
  output logic        t0_penable,
  output logic        t0_pwrite,
  output logic [31:0] t0_paddr,
  output logic [31:0] t0_pwdata,
  input  logic        t0_pready,
  input  logic [31:0] t0_prdata,
  output logic        t1_psel,
  output logic        t1_penable,
  output logic        t1_pwrite,
  output logic [31:0] t1_paddr,
  output logic [31:0] t1_pwdata,
  input  logic        t1_pready,
  input  logic [31:0] t1_prdata
);
  logic sel0, sel1;
  assign sel0 = (m_paddr[15:12] == 4'h0);
  assign sel1 = (m_paddr[15:12] == 4'h1);
  assign t0_psel = m_psel & sel0;   assign t1_psel = m_psel & sel1;
  assign t0_penable = m_penable;    assign t1_penable = m_penable;
  assign t0_pwrite = m_pwrite;      assign t1_pwrite = m_pwrite;
  assign t0_paddr = m_paddr;        assign t1_paddr = m_paddr;
  assign t0_pwdata = m_pwdata;      assign t1_pwdata = m_pwdata;
  assign m_pready  = sel0 ? t0_pready : sel1 ? t1_pready : 1'b1;
  assign m_prdata  = sel0 ? t0_prdata : sel1 ? t1_prdata : 32'hdead_beef;
  assign m_pslverr = m_psel & m_penable & ~(sel0 | sel1);
endmodule

module rv_apb_timer (
  input  logic        pclk,
  input  logic        presetn,
  input  logic        s_psel,
  input  logic        s_penable,
  input  logic        s_pwrite,
  input  logic [31:0] s_paddr,
  input  logic [31:0] s_pwdata,
  output logic        s_pready,
  output logic [31:0] s_prdata,
  output logic        irq
);
  logic [31:0] cnt, cmp;
  always_ff @(posedge pclk or negedge presetn) begin
    if (!presetn) begin cnt <= '0; cmp <= '1; end
    else begin
      cnt <= cnt + 1;
      if (s_psel && s_penable && s_pwrite) begin
        if (s_paddr[3:2] == 2'd0) cnt <= s_pwdata;
        else                      cmp <= s_pwdata;
      end
    end
  end
  assign s_pready = 1'b1;
  assign s_prdata = (s_paddr[3:2] == 2'd0) ? cnt : cmp;
  assign irq = (cnt == cmp);
endmodule

module rv_apb_gpio #(parameter int N = 8) (
  input  logic         pclk,
  input  logic         presetn,
  input  logic         s_psel,
  input  logic         s_penable,
  input  logic         s_pwrite,
  input  logic [31:0]  s_paddr,
  input  logic [31:0]  s_pwdata,
  output logic         s_pready,
  output logic [31:0]  s_prdata,
  output logic [N-1:0] gpio_o
);
  always_ff @(posedge pclk or negedge presetn) begin
    if (!presetn) gpio_o <= '0;
    else if (s_psel && s_penable && s_pwrite) gpio_o <= s_pwdata[N-1:0];
  end
  assign s_pready = 1'b1;
  assign s_prdata = {{(32-N){1'b0}}, gpio_o};
endmodule
