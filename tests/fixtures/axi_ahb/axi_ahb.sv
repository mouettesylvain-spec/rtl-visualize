// AXI4 / AXI-Lite / AXI-Stream / AHB flattened with prefixes.
module ax_master (
  input  logic clk,
  input  logic rst_n,
  output logic [3:0] m_axi_awid,
  output logic [31:0] m_axi_awaddr,
  output logic [7:0] m_axi_awlen,
  output logic [2:0] m_axi_awsize,
  output logic [1:0] m_axi_awburst,
  output logic m_axi_awvalid,
  input  logic m_axi_awready,
  output logic [63:0] m_axi_wdata,
  output logic [7:0] m_axi_wstrb,
  output logic m_axi_wlast,
  output logic m_axi_wvalid,
  input  logic m_axi_wready,
  input  logic [3:0] m_axi_bid,
  input  logic [1:0] m_axi_bresp,
  input  logic m_axi_bvalid,
  output logic m_axi_bready,
  output logic [3:0] m_axi_arid,
  output logic [31:0] m_axi_araddr,
  output logic [7:0] m_axi_arlen,
  output logic [2:0] m_axi_arsize,
  output logic [1:0] m_axi_arburst,
  output logic m_axi_arvalid,
  input  logic m_axi_arready,
  input  logic [3:0] m_axi_rid,
  input  logic [63:0] m_axi_rdata,
  input  logic [1:0] m_axi_rresp,
  input  logic m_axi_rlast,
  input  logic m_axi_rvalid,
  output logic m_axi_rready
);
  assign m_axi_awid = '0;
  assign m_axi_awaddr = '0;
  assign m_axi_awlen = '0;
  assign m_axi_awsize = '0;
  assign m_axi_awburst = '0;
  assign m_axi_awvalid = '0;
  assign m_axi_wdata = '0;
  assign m_axi_wstrb = '0;
  assign m_axi_wlast = '0;
  assign m_axi_wvalid = '0;
  assign m_axi_bready = '0;
  assign m_axi_arid = '0;
  assign m_axi_araddr = '0;
  assign m_axi_arlen = '0;
  assign m_axi_arsize = '0;
  assign m_axi_arburst = '0;
  assign m_axi_arvalid = '0;
  assign m_axi_rready = '0;
endmodule

module ax_slave (
  input  logic clk,
  input  logic rst_n,
  input  logic [3:0] s_axi_awid,
  input  logic [31:0] s_axi_awaddr,
  input  logic [7:0] s_axi_awlen,
  input  logic [2:0] s_axi_awsize,
  input  logic [1:0] s_axi_awburst,
  input  logic s_axi_awvalid,
  output logic s_axi_awready,
  input  logic [63:0] s_axi_wdata,
  input  logic [7:0] s_axi_wstrb,
  input  logic s_axi_wlast,
  input  logic s_axi_wvalid,
  output logic s_axi_wready,
  output logic [3:0] s_axi_bid,
  output logic [1:0] s_axi_bresp,
  output logic s_axi_bvalid,
  input  logic s_axi_bready,
  input  logic [3:0] s_axi_arid,
  input  logic [31:0] s_axi_araddr,
  input  logic [7:0] s_axi_arlen,
  input  logic [2:0] s_axi_arsize,
  input  logic [1:0] s_axi_arburst,
  input  logic s_axi_arvalid,
  output logic s_axi_arready,
  output logic [3:0] s_axi_rid,
  output logic [63:0] s_axi_rdata,
  output logic [1:0] s_axi_rresp,
  output logic s_axi_rlast,
  output logic s_axi_rvalid,
  input  logic s_axi_rready
);
  assign s_axi_awready = '0;
  assign s_axi_wready = '0;
  assign s_axi_bid = '0;
  assign s_axi_bresp = '0;
  assign s_axi_bvalid = '0;
  assign s_axi_arready = '0;
  assign s_axi_rid = '0;
  assign s_axi_rdata = '0;
  assign s_axi_rresp = '0;
  assign s_axi_rlast = '0;
  assign s_axi_rvalid = '0;
endmodule

module ax_lite_master (
  input  logic clk,
  input  logic rst_n,
  output logic [31:0] m_lite_awaddr,
  output logic m_lite_awvalid,
  input  logic m_lite_awready,
  output logic [31:0] m_lite_wdata,
  output logic [3:0] m_lite_wstrb,
  output logic m_lite_wvalid,
  input  logic m_lite_wready,
  input  logic [1:0] m_lite_bresp,
  input  logic m_lite_bvalid,
  output logic m_lite_bready,
  output logic [31:0] m_lite_araddr,
  output logic m_lite_arvalid,
  input  logic m_lite_arready,
  input  logic [31:0] m_lite_rdata,
  input  logic [1:0] m_lite_rresp,
  input  logic m_lite_rvalid,
  output logic m_lite_rready
);
  assign m_lite_awaddr = '0;
  assign m_lite_awvalid = '0;
  assign m_lite_wdata = '0;
  assign m_lite_wstrb = '0;
  assign m_lite_wvalid = '0;
  assign m_lite_bready = '0;
  assign m_lite_araddr = '0;
  assign m_lite_arvalid = '0;
  assign m_lite_rready = '0;
endmodule

module ax_stream_src (
  input  logic clk,
  input  logic rst_n,
  output logic [31:0] m_axis_tdata,
  output logic m_axis_tvalid,
  input  logic m_axis_tready,
  output logic m_axis_tlast,
  output logic [3:0] m_axis_tkeep,
  output logic [1:0] m_axis_tid
);
  assign m_axis_tdata = '0;
  assign m_axis_tvalid = '0;
  assign m_axis_tlast = '0;
  assign m_axis_tkeep = '0;
  assign m_axis_tid = '0;
endmodule

module ax_stream_snk (
  input  logic clk,
  input  logic rst_n,
  input  logic [31:0] s_axis_tdata,
  input  logic s_axis_tvalid,
  output logic s_axis_tready,
  input  logic s_axis_tlast,
  input  logic [3:0] s_axis_tkeep,
  input  logic [1:0] s_axis_tid
);
  assign s_axis_tready = '0;
endmodule

module ah_master (
  input  logic clk,
  input  logic rst_n,
  output logic [31:0] ahb_haddr,
  output logic [1:0] ahb_htrans,
  output logic ahb_hwrite,
  output logic [2:0] ahb_hsize,
  output logic [2:0] ahb_hburst,
  output logic [3:0] ahb_hprot,
  output logic [31:0] ahb_hwdata,
  input  logic [31:0] ahb_hrdata,
  input  logic ahb_hready,
  input  logic ahb_hresp
);
  assign ahb_haddr = '0;
  assign ahb_htrans = '0;
  assign ahb_hwrite = '0;
  assign ahb_hsize = '0;
  assign ahb_hburst = '0;
  assign ahb_hprot = '0;
  assign ahb_hwdata = '0;
endmodule

module ax_nearmiss (
  input  logic clk,
  input  logic rst_n,
  // Near misses: each is a lone or look-alike signal, none forms a bundle.
  input  logic [31:0] my_awaddr_cfg,   // 'aw' inside, not a prefix+aw channel signal
  input  logic        awvalid_only,    // single AXI-looking signal, no prefix
  output logic        data_tvalid_n,   // tvalid-like with extra suffix
  input  logic [7:0]  haddr_lo,        // haddr-like, no companion signals
  output logic        pselect,         // 'psel'-like but not APB psel
  input  logic [31:0] axi_wdata_like,
  input  logic        arvalid_x
);
  assign data_tvalid_n = awvalid_only;
  assign pselect = arvalid_x;
endmodule

module ax_top (input logic clk, input logic rst_n, input logic [31:0] cfg, output logic o);
  logic [3:0] a_awid;
  logic [31:0] a_awaddr;
  logic [7:0] a_awlen;
  logic [2:0] a_awsize;
  logic [1:0] a_awburst;
  logic a_awvalid;
  logic a_awready;
  logic [63:0] a_wdata;
  logic [7:0] a_wstrb;
  logic a_wlast;
  logic a_wvalid;
  logic a_wready;
  logic [3:0] a_bid;
  logic [1:0] a_bresp;
  logic a_bvalid;
  logic a_bready;
  logic [3:0] a_arid;
  logic [31:0] a_araddr;
  logic [7:0] a_arlen;
  logic [2:0] a_arsize;
  logic [1:0] a_arburst;
  logic a_arvalid;
  logic a_arready;
  logic [3:0] a_rid;
  logic [63:0] a_rdata;
  logic [1:0] a_rresp;
  logic a_rlast;
  logic a_rvalid;
  logic a_rready;
  logic [31:0] l_awaddr;
  logic l_awvalid;
  logic l_awready;
  logic [31:0] l_wdata;
  logic [3:0] l_wstrb;
  logic l_wvalid;
  logic l_wready;
  logic [1:0] l_bresp;
  logic l_bvalid;
  logic l_bready;
  logic [31:0] l_araddr;
  logic l_arvalid;
  logic l_arready;
  logic [31:0] l_rdata;
  logic [1:0] l_rresp;
  logic l_rvalid;
  logic l_rready;
  logic [31:0] st_tdata;
  logic st_tvalid;
  logic st_tready;
  logic st_tlast;
  logic [3:0] st_tkeep;
  logic [1:0] st_tid;
  logic [31:0] h_haddr;
  logic [1:0] h_htrans;
  logic h_hwrite;
  logic [2:0] h_hsize;
  logic [2:0] h_hburst;
  logic [3:0] h_hprot;
  logic [31:0] h_hwdata;
  logic [31:0] h_hrdata;
  logic h_hready;
  logic h_hresp;
  ax_master u_axm (.clk(clk), .rst_n(rst_n),
    .m_axi_awid(a_awid),
    .m_axi_awaddr(a_awaddr),
    .m_axi_awlen(a_awlen),
    .m_axi_awsize(a_awsize),
    .m_axi_awburst(a_awburst),
    .m_axi_awvalid(a_awvalid),
    .m_axi_awready(a_awready),
    .m_axi_wdata(a_wdata),
    .m_axi_wstrb(a_wstrb),
    .m_axi_wlast(a_wlast),
    .m_axi_wvalid(a_wvalid),
    .m_axi_wready(a_wready),
    .m_axi_bid(a_bid),
    .m_axi_bresp(a_bresp),
    .m_axi_bvalid(a_bvalid),
    .m_axi_bready(a_bready),
    .m_axi_arid(a_arid),
    .m_axi_araddr(a_araddr),
    .m_axi_arlen(a_arlen),
    .m_axi_arsize(a_arsize),
    .m_axi_arburst(a_arburst),
    .m_axi_arvalid(a_arvalid),
    .m_axi_arready(a_arready),
    .m_axi_rid(a_rid),
    .m_axi_rdata(a_rdata),
    .m_axi_rresp(a_rresp),
    .m_axi_rlast(a_rlast),
    .m_axi_rvalid(a_rvalid),
    .m_axi_rready(a_rready));
  ax_slave u_axs (.clk(clk), .rst_n(rst_n),
    .s_axi_awid(a_awid),
    .s_axi_awaddr(a_awaddr),
    .s_axi_awlen(a_awlen),
    .s_axi_awsize(a_awsize),
    .s_axi_awburst(a_awburst),
    .s_axi_awvalid(a_awvalid),
    .s_axi_awready(a_awready),
    .s_axi_wdata(a_wdata),
    .s_axi_wstrb(a_wstrb),
    .s_axi_wlast(a_wlast),
    .s_axi_wvalid(a_wvalid),
    .s_axi_wready(a_wready),
    .s_axi_bid(a_bid),
    .s_axi_bresp(a_bresp),
    .s_axi_bvalid(a_bvalid),
    .s_axi_bready(a_bready),
    .s_axi_arid(a_arid),
    .s_axi_araddr(a_araddr),
    .s_axi_arlen(a_arlen),
    .s_axi_arsize(a_arsize),
    .s_axi_arburst(a_arburst),
    .s_axi_arvalid(a_arvalid),
    .s_axi_arready(a_arready),
    .s_axi_rid(a_rid),
    .s_axi_rdata(a_rdata),
    .s_axi_rresp(a_rresp),
    .s_axi_rlast(a_rlast),
    .s_axi_rvalid(a_rvalid),
    .s_axi_rready(a_rready));
  ax_lite_master u_lite (.clk(clk), .rst_n(rst_n),
    .m_lite_awaddr(l_awaddr),
    .m_lite_awvalid(l_awvalid),
    .m_lite_awready(l_awready),
    .m_lite_wdata(l_wdata),
    .m_lite_wstrb(l_wstrb),
    .m_lite_wvalid(l_wvalid),
    .m_lite_wready(l_wready),
    .m_lite_bresp(l_bresp),
    .m_lite_bvalid(l_bvalid),
    .m_lite_bready(l_bready),
    .m_lite_araddr(l_araddr),
    .m_lite_arvalid(l_arvalid),
    .m_lite_arready(l_arready),
    .m_lite_rdata(l_rdata),
    .m_lite_rresp(l_rresp),
    .m_lite_rvalid(l_rvalid),
    .m_lite_rready(l_rready));
  ax_stream_src u_src (.clk(clk), .rst_n(rst_n),
    .m_axis_tdata(st_tdata),
    .m_axis_tvalid(st_tvalid),
    .m_axis_tready(st_tready),
    .m_axis_tlast(st_tlast),
    .m_axis_tkeep(st_tkeep),
    .m_axis_tid(st_tid));
  ax_stream_snk u_snk (.clk(clk), .rst_n(rst_n),
    .s_axis_tdata(st_tdata),
    .s_axis_tvalid(st_tvalid),
    .s_axis_tready(st_tready),
    .s_axis_tlast(st_tlast),
    .s_axis_tkeep(st_tkeep),
    .s_axis_tid(st_tid));
  ah_master u_ahb (.clk(clk), .rst_n(rst_n),
    .ahb_haddr(h_haddr),
    .ahb_htrans(h_htrans),
    .ahb_hwrite(h_hwrite),
    .ahb_hsize(h_hsize),
    .ahb_hburst(h_hburst),
    .ahb_hprot(h_hprot),
    .ahb_hwdata(h_hwdata),
    .ahb_hrdata(h_hrdata),
    .ahb_hready(h_hready),
    .ahb_hresp(h_hresp));
  logic [7:0] lo;
  assign lo = cfg[7:0];
  ax_nearmiss u_nm (.clk(clk), .rst_n(rst_n), .my_awaddr_cfg(cfg), .awvalid_only(cfg[0]),
    .data_tvalid_n(o), .haddr_lo(lo), .pselect(), .axi_wdata_like(cfg), .arvalid_x(cfg[1]));
endmodule
