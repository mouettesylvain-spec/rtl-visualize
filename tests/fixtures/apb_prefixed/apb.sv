// APB master with prefix u0_ ; note: pnse (APB5 RME) included on purpose.
module ap_master (
  input  logic        pclk,
  input  logic        presetn,
  input  logic        go,
  output logic        u0_psel,
  output logic        u0_penable,
  output logic        u0_pwrite,
  output logic [31:0] u0_paddr,
  output logic [31:0] u0_pwdata,
  output logic [3:0]  u0_pstrb,
  output logic [2:0]  u0_pprot,
  output logic        u0_pnse,
  input  logic        u0_pready,
  input  logic [31:0] u0_prdata,
  input  logic        u0_pslverr
);
  always_ff @(posedge pclk or negedge presetn) begin
    if (!presetn) begin
      u0_psel <= 0; u0_penable <= 0; u0_pwrite <= 0; u0_paddr <= '0;
      u0_pwdata <= '0; u0_pstrb <= '0; u0_pprot <= '0; u0_pnse <= 0;
    end else begin
      u0_psel    <= go;
      u0_penable <= u0_psel & ~u0_pready;
      u0_paddr   <= u0_paddr + 4;
      u0_pwdata  <= u0_prdata;
      u0_pwrite  <= u0_pslverr;
    end
  end
endmodule

// APB slave, prefix s_ ; complete bundle.
module ap_slave (
  input  logic        pclk,
  input  logic        presetn,
  input  logic        s_psel,
  input  logic        s_penable,
  input  logic        s_pwrite,
  input  logic [31:0] s_paddr,
  input  logic [31:0] s_pwdata,
  output logic        s_pready,
  output logic [31:0] s_prdata,
  output logic        s_pslverr
);
  always_ff @(posedge pclk) begin
    s_pready  <= s_psel & s_penable;
    s_prdata  <= s_paddr ^ s_pwdata;
    s_pslverr <= s_pwrite & ~s_psel;
  end
endmodule

// Bridge: two bundles with different prefixes (m_ and t_) in ONE module,
// plus an INCOMPLETE bundle x_ (only psel+penable: below the min-signal threshold)
// and a lone `penable_dbg` that has no prefix.
module ap_bridge (
  input  logic        pclk,
  input  logic        presetn,
  // bundle m_ (slave side of bridge, complete)
  input  logic        m_psel,
  input  logic        m_penable,
  input  logic        m_pwrite,
  input  logic [31:0] m_paddr,
  input  logic [31:0] m_pwdata,
  output logic        m_pready,
  output logic [31:0] m_prdata,
  // bundle t_ (master side of bridge, complete)
  output logic        t_psel,
  output logic        t_penable,
  output logic        t_pwrite,
  output logic [31:0] t_paddr,
  output logic [31:0] t_pwdata,
  input  logic        t_pready,
  input  logic [31:0] t_prdata,
  // incomplete bundle
  output logic        x_psel,
  output logic        x_penable,
  output logic        penable_dbg
);
  assign t_psel = m_psel;
  assign t_penable = m_penable;
  assign t_pwrite = m_pwrite;
  assign t_paddr = m_paddr;
  assign t_pwdata = m_pwdata;
  assign m_pready = t_pready;
  assign m_prdata = t_prdata;
  assign x_psel = m_psel;
  assign x_penable = m_penable;
  assign penable_dbg = m_penable;
endmodule

module ap_top (input logic pclk, input logic presetn, input logic go, output logic dbg);
  logic        w_psel, w_penable, w_pwrite, w_pready, w_pslverr, w_pnse;
  logic [31:0] w_paddr, w_pwdata, w_prdata;
  logic [3:0]  w_pstrb;
  logic [2:0]  w_pprot;
  logic        b_psel, b_penable, b_pwrite, b_pready;
  logic [31:0] b_paddr, b_pwdata, b_prdata;
  logic        x1, x2;

  ap_master u_m (
    .pclk(pclk), .presetn(presetn), .go(go),
    .u0_psel(w_psel), .u0_penable(w_penable), .u0_pwrite(w_pwrite),
    .u0_paddr(w_paddr), .u0_pwdata(w_pwdata), .u0_pstrb(w_pstrb),
    .u0_pprot(w_pprot), .u0_pnse(w_pnse),
    .u0_pready(w_pready), .u0_prdata(w_prdata), .u0_pslverr(w_pslverr));

  ap_bridge u_br (
    .pclk(pclk), .presetn(presetn),
    .m_psel(w_psel), .m_penable(w_penable), .m_pwrite(w_pwrite),
    .m_paddr(w_paddr), .m_pwdata(w_pwdata), .m_pready(w_pready), .m_prdata(w_prdata),
    .t_psel(b_psel), .t_penable(b_penable), .t_pwrite(b_pwrite),
    .t_paddr(b_paddr), .t_pwdata(b_pwdata), .t_pready(b_pready), .t_prdata(b_prdata),
    .x_psel(x1), .x_penable(x2), .penable_dbg(dbg));

  ap_slave u_s (
    .pclk(pclk), .presetn(presetn),
    .s_psel(b_psel), .s_penable(b_penable), .s_pwrite(b_pwrite),
    .s_paddr(b_paddr), .s_pwdata(b_pwdata),
    .s_pready(b_pready), .s_prdata(b_prdata), .s_pslverr(w_pslverr));
endmodule
