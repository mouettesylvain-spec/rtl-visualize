# 07 Testing policy  _(owner: qa-engineer · status: v1)_
**No task is DONE without the tests listed in its brief.** QA agent reviews coverage vs acceptance criteria.
- Unit tests in owning crate; `proptest` for round-trips, hash stability, losslessness (expand(collapse(x))==x), regex edge cases.
- Golden/snapshot (`insta`) for ModuleDb dumps, bundled views, layout output.
- Incremental: leaf body change -> parent DB bytes identical; leaf port change -> parent rebuilt.
- Frontend integration vs real slang (`RTLV_SLANG`; skip with explicit message if absent).
- Fixtures (`tests/fixtures/`): hier (exists), generates/params, packages, structs, interfaces+modports, APB/AXI/AHB prefixed buses, missing child, recursive params, mini-RISC-V core (pipeline + CSR + custom-extension unit).
- Benchmarks (`criterion`) with thresholds from 00; synthetic generator for N instances / M nets.
- Render: headless wgpu (software adapter) snapshots per theme; picking. UI: egui interaction tests. Theme contrast unit tests.
- Gate: `scripts/check.sh` = fmt, clippy -D warnings, test, bench-smoke.

## Fixture validation (T7a)
`scripts/validate_fixtures.sh` runs slang on every fixture (top from each README `**Top:**` line; `RTLV_SLANG` overrides binary) plus the synthetic generator at 100 and 10000 instances; `errors/*.sv` must fail. Exits non-zero on any mismatch. Fixture catalog: `tests/fixtures/README.md`; per-fixture `expected.md` lists the DB content a correct frontend must produce.

## Benchmarks and CI gate (T7b)
- Crate `crates/rtlv-bench` (depends on db, frontend, heur, layout only). `benches/budgets.rs` (no statistics, plain main) measures each workload (median of 5) and exits non-zero in release when a budget is exceeded; `benches/criterion.rs` holds the statistical criterion benches (`-- --test` = run once, smoke).
- Budgets enforced: db write+open 100k nets < 1 s (T1); `Design::trace` 1k instances < 100 ms cold and warm (00); `build_view` 10k ports with `all_presets()` < 50 ms (T3a); `merge_parallel_edges` 10k instances < 100 ms (T3c); layout 500 nodes/1000 edges < 200 ms (00); frontend build of `gen_synthetic` 10k instances < 90 s (00 cold-build budget, slang+build). Info only: db open, mini_riscv build.
- Frontend benches/tests need slang (`RTLV_SLANG`) and python3; they skip with a message otherwise. Debug builds report but do not enforce budgets.
- `scripts/bench_smoke.sh` = budgets bench + criterion `--test`. `scripts/check.sh [--bench]` = fmt, clippy -D warnings, test, and with `--bench` the smoke run.
- Cross-crate integration tests: `crates/rtlv-bench/tests/cross_crate.rs` (slang -> frontend -> Design/trace -> heur with `all_presets()` -> layout on the fixture corpus). Coverage review of finished tasks: `docs/handoffs/T7b-review.md`.

## Live editing (T28)
- `crates/rtlv-bench/tests/live_scenarios.rs`: adversarial saves end to end through the app (real slang, watcher and build threads, fake canvas, every frame checked). It is why `rtlv-bench` also dev-depends on `rtlv-app` and `rtlv-scene` (and egui). `scripts/live_scenarios.sh [--mnt DIR] [--ignored]` runs it with the helper and with stock slang; the `/mnt` (polled) case runs only with `--mnt`.
- Open defects are kept as `#[ignore = "T28 bug: ..."]` tests that assert the wanted behaviour; remove the attribute with the fix.
- Release targets need a display and are measured, not gated: `scripts/live_measure.py saves|supersede` (save-to-view, viewer memory, cache generations, superseded slang). CVA6 runs copy the checkout into a scratch directory.
- `examples/issue_report.rs` dumps the Issues list (`--refs`: with references) of a built design for checks against the sources.
- Environment-gated tests pass without running when unset: `RTLV_CVA6_INDEX`, `RTLV_IBEX_INDEX`, `RTLV_IBEX_SRC` (dir with `ibex.f` + `ibex/`, scene stability), `RTLV_IBEX_REPO` / `RTLV_CVA6_REPO` (ibex / cva6 git checkouts, real UVM testbench tests, T44).
- Tests that spawn processes must not assume that a socket or pipe closed in a parallel test is gone at once: a child between fork and exec still holds it.

## UVM (ADR-0013)
- `tests/fixtures/uvm_apb` (README: expected tree per test). UVM-dependent tests need `RTLV_UVM_HOME` (UVM 1.2) and pass without running when unset, like the slang skip. `scripts/uvm_spike.sh` measures the slang cost.
- Overlay and dump parsing are tested with committed dump files; a real simulator is never needed in CI. Manual: Questa/VCS run with `uvm/rtlv_uvm_dump.sv` compared with `print_topology`.
