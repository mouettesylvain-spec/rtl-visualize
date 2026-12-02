# Expected DB (top `rp_top`)
Modules: rp_top plus 4 specializations of rp_node: DEPTH=3,2,1,0 (W=8). Recursion is bounded by DEPTH; the DB must key on (module, params), not name only, so there is no cycle.
Instances: rp_top: u_tree. rp_node(D>0): `g_rec.u_l`, `g_rec.u_r` (children DEPTH-1). rp_node(0): no instances.
Total elaborated rp_node instances under rp_top: 1+2+4+8 = 15 (8 of them DEPTH=0).
Nets: g_rec.ql, g_rec.qr (generate-scoped) in D>0.
