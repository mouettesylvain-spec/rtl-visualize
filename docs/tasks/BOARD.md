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
