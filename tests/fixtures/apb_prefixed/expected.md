# Expected DB (top `ap_top`)
Modules: ap_top, ap_master, ap_slave, ap_bridge. Instances in ap_top: u_m, u_br, u_s.
Ports ap_master: pclk,presetn,go; u0_{psel,penable,pwrite,paddr,pwdata,pstrb,pprot,pnse,pready,prdata,pslverr}.
Bundle expectations (for the heuristics crate; APB):
- ap_master: ONE bundle prefix `u0_` (protocol APB, 11 signals incl. APB5 `pnse`); clk/reset (`pclk`,`presetn`) NOT in bundle.
- ap_slave: ONE complete bundle prefix `s_` (8 signals).
- ap_bridge: TWO bundles `m_` and `t_` (7 signals each, different directions); `x_` (psel, penable only) is INCOMPLETE: must NOT bundle (or be flagged partial); `penable_dbg` must NOT bundle (suffix, not prefix match).
- ap_top: nets w_*, b_* form candidate bundles `w_` (11 signals) and `b_` (7 signals); x1,x2 unrelated.
Note: s_pslverr is wired to w_pslverr deliberately (cross-bundle connection).
