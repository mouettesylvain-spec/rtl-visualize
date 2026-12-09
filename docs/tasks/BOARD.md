# Task board (orchestrator-owned)
Done = acceptance + Tests section green + handoff note + QA review (T7) for contract-level tasks.
| ID | Task | Owner | Deps | Contracts | Status |
|----|------|-------|------|-----------|--------|
| T0 | Refine docs with user | orchestrator | – | all | DONE (v1) |
| T1 | rtlv-db: types, strings, columnar tables, rkyv+zstd io, hashing | db-engineer | T0 | 02 | DONE (verified: 13 tests, clippy clean; see handoffs/T1.md) |
| T1b | rtlv-db: Design loader, link, inverse indices, trace queries | db-engineer | T1 | 02 | DONE (verified: 23 tests, clippy clean; see handoffs/T1b.md) |
| T1c | rtlv-db: flow edges (schema v2) for assigns/processes | db-engineer | T1b | 02 | DONE (verified; see handoffs/T1c.md) |
| T2a | frontend: slang runner, module/param discovery | frontend-engineer | T1 | 02,03 | DONE (verified: 15 tests incl. real slang, clippy clean; see handoffs/T2a.md) |
| T2b | frontend: JSON→ModuleDb (nets, slices, drivers, types) + scale spike | frontend-engineer | T2a | 02,03 | DONE (verified: 44 tests; spike in handoffs/T2b.md) |
| T1d | rtlv-db: schema v3 (resolve gen_path, connection flags, unresolved conns) | db-engineer | T2b | 02 | DONE (verified; see handoffs/T1d.md) |
| T2c | frontend: hierarchical build + incremental cache | frontend-engineer | T2b,T1b | 02,03 | DONE (verified; leaf edit re-emits direct parents only; proposal deferred; see handoffs/T2c.md) |
| T2d | frontend: adopt schema v3 APIs (flags, unresolved conns) + refresh goldens | frontend-engineer | T1d,T2c | 02,03 | DONE (verified; see handoffs/T2d.md) |
| T3a | heur: core view model + conventions engine/TOML layering | heuristics-engineer | T1 | 02,04 | DONE (verified: 11 tests, clippy clean; see handoffs/T3a.md) |
| T3b | heur: presets (AMBA etc.) + struct/interface collapse | heuristics-engineer | T3a | 04 | DONE (verified: 18 tests; use all_presets(); see handoffs/T3b.md) |
| T3c | heur: global-net hiding, parallel edges, pass-through | heuristics-engineer | T3a | 04 | DONE (verified: 7 tests; see handoffs/T3c.md) |
| T8 | integration crate rtlv-scene: DB+heur+layout -> render Scene, info, search, trace | layout-engineer | T1d,T2c,T3*,T4,T5p | 02,04,05 | DONE (verified: 9 tests + full check.sh; see handoffs/T8.md) |
| T4 | layout: layered layout + routing, per-module cache | layout-engineer | T3a | 05 | DONE (verified: 16 tests debug+release; see handoffs/T4.md) |
| T5 | render: wgpu scene, camera, LOD, picking, themes | render-engineer | T4 | 05 | DONE (headless verified: 64 tests, screenshots; real GPU + egui surface + 60fps NOT verified; see handoffs/T5.md) |
| T6a | app: shell, tree, info panel, search, theme toggle | ui-engineer | T5 | 05,06 | DONE (headless verified: 28 tests; windowed app + RenderCanvas NOT run; see handoffs/T6a.md) |
| T6b | app: convention editor, expand/collapse, signal trace | ui-engineer | T6a,T3b | 04,06 | DONE (headless verified; see handoffs/T6b.md, T6b-proposal.md) |
| T7a | QA: fixture corpus + validation script + synthetic generator | qa-engineer | T0 | 07 | DONE (verified 16/16; see handoffs/T7a.md) |
| T7b | QA: benches, CI, coverage review of finished tasks | qa-engineer | T2b | 07 | DONE (verified: 10 tests + budgets pass; see handoffs/T7b.md, T7b-review.md) |
| T5p | render prototype on synthetic data (T5p-render-prototype.md) | render-engineer | T0 | 05 | DONE (headless verified: 45 tests, screenshots; windowed + 60fps NOT verified; see handoffs/T5p.md) |
Parallel after T1: T2a ∥ T3a ∥ T7(fixtures).
| T9a | canvas redesign: flat infinite canvas, crisp text, one wire per bundle (ADR-0007) | render-engineer | T5,T8 | 04,05 | DONE (headless verified: 307 tests; see handoffs/T9a.md) |
| T9b | app: resize bug, motion, chrome restyle, convention editor, trace panel | ui-engineer | T9a | 05,06 | DONE (check.sh green; windowed screenshots; fullscreen fix awaits user confirmation; see handoffs/T9b.md) |
| T10 | frontend: unchanged-rebuild determinism (CVA6) | frontend-engineer | T2c | 02,03 | DONE (worker-verified; unchanged CVA6 rerun ~0.3 s; see handoffs/T10.md) |
| T11 | heur: grouping suggestions + rule inference (ADR-0008) | heuristics-engineer | T3b | 04 | DONE (worker-verified; see handoffs) |
| T12 | scene/layout/render: movable blocks, dense merge, readability, multi-select | render-engineer | T9a | 05,06 | DONE (worker-verified; see handoffs) |
| T13 | app: drag, multi-select bundling, suggestions panel, long params, project file | ui-engineer | T11,T12 | 04,05,06 | DONE (check.sh 408 green; real-window injected input; see handoffs/T13.md) |
| T14 | app: panel flash, dive rule, convention data-loss bugs, open-in-editor | ui-engineer | baseline | 06 | DONE (check.sh 467 green; see handoffs) |
| T15 | frontend: live build API (cancel, partial, generations, extra tops) | frontend-engineer | ADR-0009 | 02,03 | DONE (check.sh 467 green; see handoffs) |
| T16 | app: watcher, build controller, hot swap, remap, error banner | ui-engineer | T14,T15 | 06 | DONE (check.sh --helper 545 green; see handoffs) |
| T17a | C++ slang helper (spike gate, then parity) | frontend-engineer | ADR-0010 | 03 | DONE (worker-verified: CVA6 slang step 0.4-0.8 s vs 42-45 s; see handoffs/T17a.md) |
| T17b | frontend: helper discovery, fallback, canonical wide values | frontend-engineer | T15,T17a | 03 | DONE (check.sh --helper 545 green; see handoffs) |
| T18 | scene: change set old vs new module | layout-engineer | T15 | 05 | DONE (check.sh --helper 545 green; see handoffs) |
| T19 | render: framing, anchoring, "new" marker | render-engineer | ADR-0009 | 05 | DONE (check.sh --helper 545 green; see handoffs) |
| T20 | follow edits, orphan modules, notify socket, VS Code + Neovim plugins | ui-engineer | T16,T18,T19 | 06 | DONE (check.sh --helper 663 green; see handoffs) |
| T21 | layout: order hint for stability across edits | layout-engineer | T18 | 05 | DONE (worker-verified; app wiring in T24; see handoffs/T21.md) |
| T22 | db: schema v4 references, connectivity, trace fix (ADR-0011 to write) | db-engineer | ADR-0011 | 02 | DONE (db 57 tests; see handoffs/T22.md) |
| T23 | frontend: capture references | frontend-engineer | T22,T17b | 03 | DONE (check.sh --helper 663 green; see handoffs) |
| T24 | scene+render: unconnected markers and stubs | layout/render | T22,T23,T21 | 05 | DONE (check.sh --helper 663 green; see handoffs/T24.md) |
| T25 | app: reference panel, Issues list | ui-engineer | T23,T24,T20 | 06 | DONE (see handoffs/T25.md) |
| T26 | heur: format-preserving convention edits | heuristics-engineer | ADR-0012 | 04 | DONE (worker-verified; see handoffs/T26.md) |
| T27 | app: conventions window | ui-engineer | T26 | 06 | DONE (check.sh --helper 663 green; see handoffs) |
| T28 | QA review and benchmarks per milestone | qa-engineer | milestones | 07 | DONE (701 green; 2 high findings -> T29, others -> T30; see handoffs/T28.md) |
| T29 | frontend: runaway elaboration guard, non-UTF-8 sources | frontend-engineer | T28 | 03 | DONE (check.sh --helper green; see handoffs) |
| T30 | app/cli: reload memory, test race, notices, temp cleanup | ui-engineer | T28 | 06 | DONE (check.sh --helper green; see handoffs) |
| T31 | spike: UVM 1.2 testbench through slang (class/phase bodies in AST, cost of UVM lib, helper) — go/no-go for UVM view | frontend-engineer | user plan (UVM view) | 03 | DONE (GO; uvm_spike.sh green with RTLV_UVM_HOME=/home/pc/uvm-1.2; see handoffs/T31.md) |
| ADR-0013 | UVM testbench view: decisions + amendments 01,02,03,05,06,07 | orchestrator | T31 | all | DONE (accepted 2026-12-08) |
| T32 | db: TbDb schema v5, resolve_testbench, topology dump + overlay | db-engineer | ADR-0013 | 02 | DONE (db 125 tests; workspace red only on 6 frontend goldens v4->v5 + helper_parity UVM skip, fixed in T33; see handoffs/T32.md) |
| T36 | UVM topology dump package + fixture dumps (Verilator best effort) | qa-engineer | ADR-0013 | 07 | DONE (check green; package compiled in slang only, fixture dumps hand-written; Verilator 5.020 cannot parse UVM 1.2; user to verify on Questa/VCS, see handoffs/T36.md) |
| T33 | frontend + helper: --uvm, package scopes/skip uvm_pkg, TbDb extraction, live | frontend-engineer | T32 | 03 | DONE (check.sh --helper green with RTLV_UVM_HOME; helper protocol 2; uvm_apb helper 0.5 s vs stock 2.3 s; see handoffs/T33.md) |
| T34 | scene/layout/render: testbench scene, kind styles, lifted connections, overlay styles | layout/render | T32 | 05 | DONE (scene/layout/render tests green; snapshots t34-*.png checked; boxes not draggable yet -> T35; see handoffs/T34.md) |
| T35 | app/cli: testbench root, test picker, info, vif jump, overlay flags, rtlv uvm-tree | ui-engineer | T33,T34,T36 | 06 | DONE (check.sh --helper green; screenshots t35-*.png checked; scenes built on UI thread; see handoffs/T35.md) |
| T37 | QA review of UVM milestone | qa-engineer | T35 | 07 | DONE (check green; 1 high, 3 medium, low list; 9 ignored defect tests; fixes T38-T41; see handoffs/T37.md) |
| T32b | db: overlay matches unknown-count loop `name[*]` to run-time `name_N` | db-engineer | T32 | 02 | MERGED into T38 |
| T38 | db: overlay loop matching (absorbs T32b), UVM port aliases, library type compare, run-time kinds, imp roles, `[*]` naming, is_abstract, diagnostics -> issues, condition texts | db-engineer | T37 | 02 | DONE (db green; adv dump 110 -> 0 differences, apb 0/0/9 unchanged; schema v6; other-crate expectation updates in T39/T40c/T41; see handoffs/T38.md) |
| T39 | frontend: is_abstract, uvm_object creates, compare.py generic over UVM fixtures; move uvm_adv under tests/fixtures | frontend-engineer | T38 | 03 | DONE (check.sh --helper green, compare.py 81/81; uvm_adv moved to tests/fixtures; see handoffs/T39.md) |
| T40 | scene: focus port wired to a child drawn as one tag | layout-engineer | T37 | 05 | DONE (scene tb tests + uvm_review tag test green; see handoffs/T40.md) |
| T41 | app/cli: testbench issues, wording, overlay-aware bound list, wrapped lines, reveal zoom, natural sort, concrete tests only | ui-engineer | T38,T39 | 06 | DONE (check.sh --helper green; t41-*.png checked; see handoffs/T41.md) |
| T40b | scene: own-port tags and outside-connection tags can merge when labels coincide (e.g. `ap`); natural sort of child boxes (`agt_2` < `agt_10`) | layout-engineer | T40 | 05 | DONE (rtlv-scene green; equal labels still both read `ap`, hover disambiguates; see handoffs/T40.md) |
| T40c | scene: `slave_[*]` test expectation + hover shows status text as is (no "if" prefix) after T38 | layout-engineer | T38 | 05 | DONE (rtlv-scene tests green; see handoffs/T40.md) |
| T42 | qa: validate_fixtures.sh vs UVM fixtures (no expected.md): add expected.md or skip UVM fixtures | qa-engineer | T39 | 07 | DONE (validate_fixtures 18/18 with UVM, 16+2 skipped without; see handoffs/T42.md) |
| T43 | frontend: real-TB gaps found on ibex/CVA6 (2026-12-09): (1) user `uvm_object` classes created with `create("x", this)` shown as COMP children (ibex cfgs); (2) kinds through typedef'd specializations (`typedef uvm_sequencer#(T) X`, `typedef push_pull_agent#(..) X`) -> COMP; (3) ibex sequencer `addr_ph_port` fifo not found (connection Unknown); (4) build_phase delegating to own helper methods (CVA6 `create_env()`/`create_components()`, extern methods) not followed -> empty tree | frontend-engineer | T39 | 03 | DONE (helper methods, objects, typedefs, ctor-created fifos; ibex + CVA6 trees populated; follow-ups T44-T47; see handoffs/T43.md) |
| T44 | env-var clash: `RTLV_IBEX_SRC` means different things in rtlv-scene/tests/stability.rs and rtlv-frontend/tests/uvm_real_ibex.rs; frontend tests move to `RTLV_IBEX_REPO`/`RTLV_CVA6_REPO` (07 updated) | frontend-engineer | T43 | 07 | DONE (frontend real-TB tests use RTLV_IBEX_REPO/RTLV_CVA6_REPO; see handoffs/T44.md) |
| T45 | db+frontend: "reaches UVM base" flag so flattened agents with a user base keep is_active resolution (ADR amendment + schema v7; T45a db, T45b frontend) | db-engineer, frontend-engineer | T43 | 02,03 | DONE (schema v7 `reaches_uvm_base`; flattened passive agents drop ActiveOnly children; see handoffs/T45a.md, T45b.md) |
| T46 | frontend: substitute class type parameters through specializations (lowRISC `dv_base_agent#(.., DRIVER_T, ..)` children show `*_T` COMP, duplicate driver issue, Unknown fifo connections) | frontend-engineer | T44 | 03 | DONE (type params substituted, if/else same child merged, created class recorded; ibex scrambling agent DRV/SQR/MON; see handoffs/T46.md) |
| T47 | frontend: config_db/other issues from macro-expanded code show `<Call> at line N`; show the macro invocation text | frontend-engineer | T46 | 03 | DONE (macro invocation quoted; no `<Call>` on CVA6; see handoffs/T47.md) |
| T48 | frontend: elements of interface instance arrays (`rvfi_instr_if[0]`, CVA6 `rvfi_csr_<csr>_if[i]` from `RVFI_CSR_ASSIGN`) are stored with an empty name -> blank hierarchy rows | frontend-engineer | – | 03 | DONE (elements named `name[idx]`, gen_path per T1d; fixture iface_arrays; see handoffs/T48.md) |
| T49 | (ADR-0014) connections to interface members (`.debug_req_i(dut_if.debug_req)`, `assign x_if[i].sig = ...`) are not stored, so TB interfaces look isolated: new connection kind (ADR + schema), frontend extraction, layout/scene edges | db, frontend, layout/scene | T48 | 02,03,05 | DONE (schema v8 IfaceMember nets; frontend extraction incl. arrays/genvars; member pins + wires; ibex dut wired to dut_if/irq_vif/mem vifs; deep `dut.*` refs out of scope; see handoffs/T49a-c.md, img/t49-ibex.png) |
| T50 | scripts/view_cva6_uvm.sh: patch a copy of `verif/env/uvme/reg/cva6_csr_reg_file.sv` (`sample()` public vs protected in `uvm_reg`, 126 of 139 slang errors); remaining 13 are core-v-verif strictness (modport as value, generic `uvml_mem_c::type_id`, task from function) | orchestrator/qa | – | – | DONE (CVA6 139 -> 13 slang errors; symlinked copies so "Open in editor" edits the checkout; T47-era remaining 13 are core-v-verif strictness) |
