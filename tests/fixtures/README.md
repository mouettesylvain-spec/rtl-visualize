# Fixtures
Each dir: `README.md` (purpose, `**Top:**` line, optional `**Extra slang flags:**`), `expected.md` (what a correct DB contains), `*.sv`. `hier.sv` (top `top`) is the original single-file fixture.
Validate: `scripts/validate_fixtures.sh` (env `RTLV_SLANG`, `RTLV_UVM_HOME`; only top-level `*.sv` of each dir are compiled).
UVM fixtures (dir `uvm_*`): flags start with `+incdir+$RTLV_UVM_HOME/src $RTLV_UVM_HOME/src/uvm_pkg.sv` (the script expands `$RTLV_UVM_HOME`);
compiled with UVM 1.2 when `RTLV_UVM_HOME` is set, else reported `SKIP` (README + expected.md still required). `expected.md` holds the
expected static tree per test class (`## <test>` + verbatim `rtlv uvm-tree <cache> --test <test>`); the README holds the run-time topology. Benchmarks: `scripts/gen_synthetic.py <instances> <nets> [--out DIR]` (top `syn_top`).
| dir | top | covers |
|---|---|---|
| params_generates | pg_top | param overrides, generate for/if, nested gen paths |
| packages_structs | ps_top | packages, packed structs/enums, unpacked arrays |
| interfaces_modports | im_top | interfaces, modports, interface ports |
| apb_prefixed | ap_top | APB prefix bundles, incomplete + dual-prefix |
| axi_ahb | ax_top | AXI4/Lite/Stream/AHB + near-miss names |
| missing_child | mc_top | unresolved instance (needs `--ignore-unknown-modules`) |
| recursive_params | rp_top | bounded recursive instantiation |
| iface_arrays | ia_top | interface/module instance arrays (1-D, 2-D, in a generate): elements named `name[idx]` |
| mini_riscv | rv_top | RV32 5-stage core, CSR, APB bus, ext_custom |
| uvm_apb | tb_top | UVM 1.2 APB testbench: agents, analysis/seq-item ports, type override |
| uvm_adv | adv_tb_top | UVM 1.2 real-world styles: loops, nested envs, cfg objects, inst overrides |
| uvm_helpers | hlp_tb_top | UVM 1.2 core-v-verif style: build_phase via extern helper methods, derived-test override, typedef'd components, cfg objects |
| errors | - | each file must fail in slang |
