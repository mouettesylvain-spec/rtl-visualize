# iface_arrays (T48 fixture, extended by T49)
Instance arrays: every element must be its own instance named `name[idx]` (declared range values; 2-D `name[i][j]`), never an empty name.
**Top:** `ia_top`

Files: `ia_if.sv` (interfaces `ia_if`, `ia_outer` nesting an `ia_if inner`), `ia_leaf.sv` (flop `ia_leaf`), `ia_top.sv`.
- `ia_if x_if [1:0]`: elements `x_if[1]`, `x_if[0]`.
- `ia_if grid_if [0:1][2:0]`: elements `grid_if[0][2]` .. `grid_if[1][0]` (6).
- `ia_leaf u_leaf [0:2]`: elements `u_leaf[0..2]`, `q` connected to slices of the unpacked `dout`.
- generate `g[i]` assigns `x_if[i].valid`/`.data` (array elements used through member access) and holds `ia_leaf u_g [1:0]` (elements `u_g[1]`, `u_g[0]`, gen_path `g[i].u_g[k]`).
- T49 (ADR-0014): `ia_if bus_if`, `ia_outer o_if`; `ia_leaf u_bus (.d(bus_if.data), .q(grid_if[0][0].data))` (input and output connected to members), `assign bus_if.data = din`, `assign low = bus_if.data[3:0]` (part-select), `assign o_if.inner.valid = din[1]` (nested member), `always_ff ... bus_if.valid <= o_if.inner.valid` (process).
