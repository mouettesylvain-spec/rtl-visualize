# Expected DB (top `ax_top`)
Modules: ax_top, ax_master, ax_slave, ax_lite_master, ax_stream_src, ax_stream_snk, ah_master, ax_nearmiss. Instances in ax_top: u_axm,u_axs,u_lite,u_src,u_snk,u_ahb,u_nm.
Bundles (heuristics):
- ax_master: `m_axi_` AXI4 full (AW,W,B,AR,R channels; 29 signals), master direction. ax_slave: `s_axi_` same, slave direction.
- ax_lite_master: `m_lite_` AXI4-Lite (17 signals, no id/len/size/burst/last).
- ax_stream_src/snk: `m_axis_` / `s_axis_` AXI-Stream (tdata,tvalid,tready,tlast,tkeep,tid).
- ah_master: `ahb_` AHB (haddr,htrans,hwrite,hsize,hburst,hprot,hwdata,hrdata,hready,hresp).
- ax_top nets `a_*` (AXI4), `l_*` (Lite), `st_*` (Stream), `h_*` (AHB) form candidate bundles of the same protocols.
- ax_nearmiss: NO bundles. Ports my_awaddr_cfg, awvalid_only, data_tvalid_n, haddr_lo, pselect, axi_wdata_like, arvalid_x are near-miss names; clk/rst_n are clock/reset.
