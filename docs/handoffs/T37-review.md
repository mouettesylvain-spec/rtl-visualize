# T37 review: UVM testbench view (T32-T36 against ADR-0013)

Inputs: `crates/rtlv-bench/tests/fixtures/uvm_adv/` (new review fixture + hand-written `topology_adv_test.json`, valid per `scripts/uvm_dump_check.sh`), `crates/rtlv-bench/tests/uvm_review.rs` (4 passing review tests, 1 perf test, 9 ignored defect tests), real window (WSLg, `--script`, isolated XDG/session/project), screenshots `docs/handoffs/img/t37-*.png`.
Run: `RTLV_UVM_HOME=... cargo test -p rtlv-bench --test uvm_review -- --include-ignored --nocapture` (ignored ones fail = defect present). `RTLV_T37_BIG=1` adds 4k/10k components to the perf test.
Fixture location: not `tests/fixtures/uvm_adv` because `helper/test/compare.py` (run by `check.sh --helper`) checks for `apb_pkg` in every UVM fixture and then crashes on `json.loads("\n")` (finding 6).

## 1. Overlay false differences on real UVM dumps (HIGH, rtlv-db; partly rtlv-frontend)
The adv dump (a correct-by-construction `adv_test` run) gives **110 differences**; none is a real static/run-time disagreement. About 96 come from loops (`lanes[*]` has an Unknown name and cannot match; `mon[*]` is T32b), 14 from alias names and library type names, which every testbench with a subscriber or a fifo `get` will show:
- Alias port names: `uvm_subscriber::analysis_export` is created as `new("analysis_imp", this)`, so the run-time port is `cov.analysis_imp`; TLM fifo `blocking_get_export` (and `get_export`, `peek_export`, ... ) are handles to the `get_peek_export` object. Static `cov.analysis_export` / `err_fifo.blocking_get_export` -> StaticOnly pin + edge, run-time name -> RuntimeOnly pin + edge (see `t37-adv-overlay-alias-light.png`: two pins on `cov`). Test `overlay_maps_uvm_alias_port_names`. Every testbench with a subscriber or a fifo `get` hits this.
- Library type names: `get_type_name()` of `uvm_tlm_analysis_fifo#(adv_item)` is `uvm_tlm_analysis_fifo #(T)` -> "sim: ..." class chip and a difference. Test `overlay_uvm_library_type_names_are_not_differences`.
- `name[*]` not matched to `name_N` (known follow-up T32b, still TODO): `mon[*]` + `mon_0`, `mon_1` all differences. Test `overlay_matches_unknown_count_loops`. `foreach` over a dynamic agent array is the most common multi-agent style.
- Run-time-only nodes whose type is a TbDb class (`adv_agent`) get kind COMP instead of AGT/DRV (LOW). Test `runtime_only_nodes_take_the_kind_of_a_known_class`.
Ideas: alias table for UVM built-ins (subscriber `analysis_export`->`analysis_imp`; fifo `*_export` aliases -> `get_peek_export`/`put_export`); compare class names after stripping `#(...)` when the run-time one is `#(T)` and the static base is a `uvm_*` class.

## 2. Abstract base test is listed and is the default (MEDIUM, rtlv-frontend + rtlv-db)
`virtual class adv_base_test extends uvm_test` + `run_test()` without a literal: `tests()` = [adv_base_test, adv_inst_test, adv_test], default = adv_base_test (picker shows it, `rtlv uvm-tree` prints "adv_base_test (first test class)"). ADR-0013 says "first *concrete* test class". TbDb has no abstract flag (schema change: proposal needed). Test `default_test_skips_virtual_classes`.

## 3. TbDb diagnostics are not visible anywhere (MEDIUM, rtlv-db or rtlv-app/rtlv-cli)
`TbDb.diagnostics` (e.g. "component created with a parent other than `this`; not shown") never reach `ComponentTree.issues`; neither the info panel nor `rtlv uvm-tree` prints them, so such components are dropped silently from the user's point of view. Test `tbdb_diagnostics_reach_tree_issues` (builder-level).
Related (LOW, rtlv-frontend): `cfg = adv_agent_cfg::type_id::create("cfg")` (a `uvm_object`) produces that diagnostic. Test `object_creates_are_not_component_diagnostics`.

## 4. Focus port connected to a child drawn twice (LOW-MEDIUM, rtlv-scene)
Scene of `env.sb`: `err_get` is a top-row boundary tag with an open (unconnected) dot and a second `err_get` tag wired to `err_fifo.blocking_get_export` (`t37-adv-sb-duplicate-tag.png`). Test `focus_port_connected_inside_is_one_tag`.

## 5. Built-in imps reported as exports (LOW, rtlv-db/rtlv-frontend)
Built-in ports added because a connection names them: subscriber `analysis_export` and fifo `blocking_get_export` get role Export; UVM 1.2 declares them `uvm_analysis_imp` / `uvm_get_peek_imp` (the dump says `imp`). Test `builtin_subscriber_and_fifo_exports_are_imps`.

## 6. compare.py accepts only one UVM fixture (LOW, rtlv-frontend: helper/test)
`uvm_case` asserts `"apb_pkg" in pkgs` and scopes `--ast-json-scope apb_pkg` for every README with `RTLV_UVM_HOME` flags; for another package the helper (like stock) writes an empty scope ("\n", rc 0) and `json.loads` raises. Read the package names from the sources or the README instead. Helper/stock parity for uvm_adv checked by hand instead: `rtlv uvm-tree` output identical with `RTLV_SLANG_HELPER=off` for both concrete tests.

## 7. Wording / UX (LOW, rtlv-app unless noted)
- Info panel "Condition" section says "confirmed by the simulator run" for unconditional nodes (`t37-apb-overlay-env.png`); presence is not a condition: a separate "Simulator run" line, and "Condition" only when there is one (the Conditional text is fine: "only if cfg.is_active == UVM_ACTIVE").
- Condition texts from rtlv-db: "if loop count unknown (i)" on `mon[*]`, and "if loop count unknown (i); loop count unknown" on its edges (duplicated, reads as a condition).
- `name[*]` for template `mon_%0d` is `mon[*]` (rtlv-db): next to a monitor child called `mon` this reads as a monitor array; `mon_[*]` or `mon_*` keeps the template visible.
- RTL panel of `tb_top.bus` lists `env.slave_1.drv.vif` etc. without marking components that are StaticOnly in the loaded dump.
- Long connection lines in the info panel are clipped at the panel edge (no wrap), e.g. "(only if loop count unknown (i); loop count unknown) (not crea...".
- `component=PATH` reveal (and test switch) keeps the zoom (160 %) and centres the item: the parent scene and its title are cropped until F (`t37-apb-vif-back.png`).
- Children sorted by plain string (`agt_10` before `agt_2`, `agt_699, agt_7, agt_70`) in tree and layout (`t37-gen-1000-agents.png`); `print_topology` does the same, a natural sort reads better.

## Checked and fine
- uvm_adv extraction: `uvm_analysis_imp_decl` imps (Analysis Imp), `uvm_tlm_analysis_fifo` child created in the constructor (FIFO), `uvm_subscriber` (SUB), `cfg.is_active` -> Conditional (Other), virtual sequencer handles not children, env in env, env created with `new`, `foreach` on a dynamic array -> `mon[*]` unknown count with expanded connections, nested `for` with `.size()` -> Unknown `lanes[*]`, multi-dim `foreach` connect -> Unknown issue with text, `set_type_override("a","b")`, `set_inst_override_by_type`, `set_inst_override` (relative), `uvm_factory` handle `set_inst_override_by_name` (absolute), `T::type_id::set_inst_override` -> Unknown issue (ADR lists only factory methods), vif via `null`/`uvm_root::get()`, no vif on the driver fed by assignment. 5 mid-edit cuts: no panic.
- Real window: test switch (picker remembers), navigation/breadcrumb, Ctrl+K finds `err_fifo` and jumps, overlay strip/StaticOnly dashed/RuntimeOnly dotted + sim chip/class chip, vif "Show in RTL" and back from the RTL panel list, live edit adding `env_cov` + connection: rebuilt in ~0.7 s, NEW markers on box, pin and wire (`t37-adv-live-new.png`), both themes.

## Performance (release, helper; `perf_generated_testbenches`)
| components | build_design | resolve | overlay | diff_tree | worst scene | TbDb open |
|---|---|---|---|---|---|---|
| 202 (4x12) / 204 (1x50) | 0.19-0.22 s | 0.7-0.9 ms | 0.35 ms | 0.25 ms | 0.3 ms | 0.03 ms |
| ~1000 (10x25 / 1x250) | 0.18-0.19 s | 4.1 ms | 2.4 ms | 1.2 ms | 1.8 ms | 0.03 ms |
| ~4000 (1x1000 / 40x25) | 0.18 s | 19-22 ms | 12-13 ms | 6-8 ms | 13 ms | 0.03 ms |
| 10202 (100x25) | 0.19 s | 63 ms | 39 ms | 23 ms | 3 ms | 0.03 ms |
UI thread (T35 deviation): ~2.5 ms per test switch / live update / dump reload at 200 components; ~130 ms one-off hitch at 10k. Real window, frames timed over 120 forced frames: 16.8 ms/frame (vsync) for 200, 1000, 4000 and 10k components, also with 1000 rows expanded in the hierarchy; no stall seen. Scaling is superlinear (`node_index`/`children()` are linear scans), irrelevant below ~5k. Release bound in the test: < 100 ms for <= 250 components.

## Acceptance vs tests (gaps)
- No test of `uvm_push_driver`/`uvm_push_sequencer` kinds or of Put/Peek/Transport family detection on real slang (only `PortFamily::guess` code, no unit test found).
- Before T37 no real-slang test of `uvm_subscriber`, `imp_decl`, constructor-created children, `uvm_root::get()` context, abstract tests (now in uvm_review.rs).
- No egui test for the info panel texts (wording above) or for the RTL panel list under an overlay.
- Not checked: real Questa/VCS dumps (the adv and apb dumps are hand-written), Open in editor from the TB panel, drag in the TB view in the real window (covered by t35 egui test), Verilator.
