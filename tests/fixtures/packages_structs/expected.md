# Expected DB (top `ps_top`)
Files must be compiled in order: pkg.sv, top.sv.
Package `ps_pkg`: typedefs op_e (enum, 2b), req_t (packed struct, 19b: op,a,b,valid), rsp_t (packed struct, 10b: res,err), nib_t (4b); localparam DEPTH=4.
Modules: `ps_top`, `ps_alu`.
Ports ps_top: clk; req_i:req_t; mode_i:op_e; rsp_o:rsp_t; nibs_o: nib_t unpacked [4] output.
Ports ps_alu: clk; req:req_t (in); rsp:rsp_t (out).
Nets ps_top: req_q (req_t[4]), rsp_w, cur_op (op_e), nibs (nib_t[4]), mem (logic[7:0] 4x2 unpacked 2-D).
Instances: ps_top: u_alu; generate block `gn[0..3]` with assigns only.
