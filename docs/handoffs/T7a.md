# T7a handoff
- Added 9 fixture dirs under `tests/fixtures/` (hier.sv untouched), each with README (`**Top:**`) + expected.md; catalog in `tests/fixtures/README.md`.
- `scripts/validate_fixtures.sh`: all 16 checks pass (hier, 8 good fixtures, 5 error files fail as intended, synthetic 100 and 10000). Non-zero exit on mismatch.
- `scripts/gen_synthetic.py <instances> <nets> [--out DIR] [--block N]`: top `syn_top` -> blocks -> `syn_leaf`; `instances` = leaf count.
- Assumptions: `missing_child` requires slang `--ignore-unknown-modules` (README `**Extra slang flags:**`); frontend must pass it to get Unresolved. `errors/` files are validated one by one with no top.
- `packages_structs` has pkg.sv + top.sv; slang is order-independent for packages in mini_riscv (all *.sv globbed).
- mini_riscv is ~790 lines (brief said ~600); includes APB bridge/xbar/timer/gpio, `ext_custom` with ext_req_t/ext_rsp_t.
- Bundle expectations in apb_prefixed/axi_ahb expected.md are my reading of 04 naming conventions (not checked against crates); heur owner should confirm thresholds (e.g. min signals).
- Open: no Rust tests consume fixtures yet; added `docs/07-testing.md` section only.
