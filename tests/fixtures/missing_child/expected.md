# Expected DB (top `mc_top`)
Slang only elaborates this with `--ignore-unknown-modules` (the validation script and frontend must pass it).
Modules: mc_top, mc_leaf. `mc_ghost` has NO module; instance `u_ghost` in mc_top must be recorded as Unresolved (module name `mc_ghost`, param P=3, connections in->a, out->w kept by name).
Ports mc_top: a,y,z. Nets: w. Instances: u_ok (mc_leaf), u_ghost (Unresolved).
