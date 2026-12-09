# Expected (top `ia_top`)
Slang: 0 errors. Golden: `crates/rtlv-frontend/tests/snapshots/build_design__golden_iface_arrays.snap`.
`ia_top` instances (name, gen_path), one per array element, names from the declared ranges:
- `x_if[0]`, `x_if[1]` (`ia_if`), gen_path empty.
- `grid_if[0][0]` .. `grid_if[1][2]` (6, `ia_if`).
- `bus_if`, `o_if`, `u_bus` (interface instances are numbered first).
- `u_leaf[0]`, `u_leaf[1]`, `u_leaf[2]` (`ia_leaf`); `q` of `u_leaf[k]` connects `dout[k]` (`dout [0:2]` of 8 bits: `u_leaf[0]` -> bits 23:16, `u_leaf[2]` -> 7:0); `clk`/`d` shared.
- `u_g[0]`, `u_g[1]` in each generate block: gen_path `g[0].u_g[0]` .. `g[1].u_g[1]`; their `d` connects `x_if[i].data` of their own generate block (`g[0]` -> `x_if[0].data`).
No instance has an empty name; `Design::resolve` finds `ia_top.x_if[1]`, `ia_top.grid_if[1][2]`, `ia_top.u_leaf[2]`, `ia_top.g[1].u_g[0]`.
T49 (ADR-0014): `IfaceMember` nets `x_if[0].valid`, `x_if[0].data`, `x_if[1].valid`, `x_if[1].data`, `grid_if[1][2].data`, `grid_if[0][0].data`, `bus_if.data`, `bus_if.valid`, `o_if.inner.valid` (member `inner.valid`); each with its driver (assign, process, `u_bus.q` instance output) and flow edges (`din` -> members, `x_if[0].data` -> `grid_if[1][2].data`, `bus_if.data[3:0]` -> `low`, `o_if.inner.valid` -> `bus_if.valid` ProcessSeq); references for every use; no connection flag. A trace from `din[5]` reaches the pins `u_bus.d`, `g[i].u_g[k].d`.
