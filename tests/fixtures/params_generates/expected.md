# Expected DB (top `pg_top`)
Modules (per distinct parameterization): `pg_top`; `pg_grid` (ROWS=2,COLS=2,W=8) and (ROWS=1,COLS=1,W=4); `pg_row` (COLS=2,W=8), (COLS=3,W=8), (COLS=1,W=4); `pg_cell` (W=8,INV=0), (W=8,INV=1), (W=4,INV=0).
Params: pg_top.LP=2; pg_cell.{W,INV}; pg_row.{COLS,W}; pg_grid.{ROWS,COLS,W}.
Ports: pg_top clk,a[7:0],y[7:0],z[3:0]; cells/rows/grids clk,d,q (width W).
Nets: pg_row `t` unpacked array [COLS+1]; pg_grid `r` unpacked array [ROWS+1].
Instances: pg_top: u_grid, u_small. pg_grid(2,2,8): `row[0].first.u_row`, `row[1].rest.rep[0].u_row`. pg_row: `col[0].u_cell`, `col[1].u_cell` (INV = c%2). Generate-if blocks `g_inv`/`g_buf` inside pg_cell contain procedural blocks only.
Nested generate path example: `u_grid.row[1].rest.rep[0].u_row.col[2].u_cell`.
Existing `../hier.sv` (top `top`) is kept and validated too.
