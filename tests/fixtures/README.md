# Fixtures
Each dir: `README.md` (purpose, `**Top:**` line, optional `**Extra slang flags:**`), `expected.md` (what a correct DB contains), `*.sv`. `hier.sv` (top `top`) is the original single-file fixture.
Validate: `scripts/validate_fixtures.sh` (env `RTLV_SLANG`). Benchmarks: `scripts/gen_synthetic.py <instances> <nets> [--out DIR]` (top `syn_top`).
| dir | top | covers |
|---|---|---|
| params_generates | pg_top | param overrides, generate for/if, nested gen paths |
| packages_structs | ps_top | packages, packed structs/enums, unpacked arrays |
| interfaces_modports | im_top | interfaces, modports, interface ports |
| apb_prefixed | ap_top | APB prefix bundles, incomplete + dual-prefix |
| axi_ahb | ax_top | AXI4/Lite/Stream/AHB + near-miss names |
| missing_child | mc_top | unresolved instance (needs `--ignore-unknown-modules`) |
| recursive_params | rp_top | bounded recursive instantiation |
| mini_riscv | rv_top | RV32 5-stage core, CSR, APB bus, ext_custom |
| errors | - | each file must fail in slang |
