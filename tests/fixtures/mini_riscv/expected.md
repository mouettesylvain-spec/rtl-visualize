# Expected DB (top `rv_top`)
Package `rv_pkg` (word_t, reg_t, ctrl_t, ext_req_t, ext_rsp_t, if_id_t, id_ex_t, ex_mem_t, mem_wb_t, enums alu_op_e, csr_op_e).
Modules: rv_top, rv_core, rv_decode, rv_regfile, rv_alu, rv_csr, ext_custom, rv_apb_bridge, rv_apb_xbar, rv_apb_timer, rv_apb_gpio(N=8).
Instances: rv_top: u_core, u_bridge, u_xbar, u_timer, u_gpio. rv_core: u_dec, u_rf, u_ext (ext_custom), u_alu, u_csr.
Hierarchy depth 3 (rv_top/u_core/u_alu). Total instances elaborated: 1 top + 5 + 5 = 11.
Ports rv_top: clk, rst_n, gpio_o[7:0], halted. rv_core: clk,rst_n, imem_*, dmem_*, irq_ext.
Struct nets in rv_core: if_id_d/q, id_ex_d/q, ex_mem_d/q, mem_wb_d/q, wb_w, ext_req, ext_rsp, dec_ctrl.
Fanout: `clk` and `rst_n` reach every module (rv_top fanout 7 instance connections + ROM/RAM logic; inside rv_core 5 instances incl. u_ext, u_csr, u_rf; u_dec and u_alu are combinational with no clk).
Bundles: `apb_*` (rv_top/bridge 7 sig), `t0_*`,`t1_*` (xbar), `m_*` (xbar slave side), `s_*` (timer, gpio), `imem_*`, `dmem_*` (not protocol).
