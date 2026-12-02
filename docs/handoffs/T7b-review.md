# T7b coverage review (brief Tests section vs actual tests)
Method: brief Tests list compared with test names/bodies in each crate's `tests/`; cross-crate checks added in `crates/rtlv-bench/tests/cross_crate.rs`. Severity: H blocks DONE, M should fix, L nit.

| Task | Verdict | Notes |
|---|---|---|
| T1 | PASS | round-trip proptest, key stability/sensitivity (+proptest), golden dump, schema mismatch, truncated/corrupt (+proptest no-panic), empty module, 100k nets <1 s all present. Release 100k write+open ~70 ms. |
| T1b | PASS | 3-level link, lazy counts, bit-slice trace, unresolved child, 1k-instance trace <100 ms (~2 ms release), brute-force flatten proptest. L: the perf test asserts in whatever profile `cargo test` uses (debug); fine, bench gate adds release check. |
| T1c | PASS | chain of 3 assigns, slice mapping, cycle, through_seq, flow-through hierarchy, v1 rejected, round-trip proptest, flatten proptest, 100k-edge write+open. |
| T2a | PASS | argv every option, diagnostic parser, resolution order; real-slang: hier golden, -G, missing child, syntax error, nonexistent file, dedup, T7a fixtures; skips with message. |
| T2b | PASS | goldens for hier, params_generates, packages_structs, interfaces_modports, missing_child, mini_riscv; per-expression slice tests incl. struct member; complex/dynamic flagged; trace via real Design; back-ref bodies; error paths. L: no golden for apb_prefixed/axi_ahb/recursive_params (not required by brief); now covered by cross-crate build+lossless-view tests. |
| T3a | GAP (L) | All listed unit/proptest/golden tests present. `perf_10k_ports` uses `builtin_presets()` (APB only) so the 50 ms limit is never checked against the full preset set; bench gate now checks `all_presets()` (16-24 ms release). Fingerprint, layering, errors, warnings covered. |
| T3b | GAP (M) | Tests complete (per-preset pos/neg, incomplete, 2 prefixes, typed collapse, proptest, priority, fixtures). Fixture tests used hand-copied name lists; now verified against real frontend ports (apb_prefixed: u0 11 master, s 8 slave, m/t 7+7, x_/penable_dbg unbundled; axi_ahb: AXI4 29 master/slave, Lite 17, Stream 6, AHB 10, nearmiss none) and they match. M: `builtin_presets()` still loads APB only (T3b handoff; one-line fix in conventions.rs, T3a-owned); any caller using it silently loses AXI/AHB/etc. Also recommend deprecating or delegating it. |
| T3c | PASS | clk/rst detected, K boundary, regexes, restorable hidden nets, pass-through, 10k perf, proptest, golden. Hand-built DB only; cross-crate test confirms clk/rst_n global and sorted/deterministic edges on the real mini_riscv top. |
| T4 | PASS | goldens chain/diamond/fanout/cycle/disconnected/self-loop/boundary, proptest (overlap, port order, determinism), perf 500/2000, fallback, cache. Cross-crate layout of real mini_riscv top (no overlap, deterministic) passes. L: crossing quality untested (no metric; handoff lists it open). |
| T7a | PASS | `scripts/validate_fixtures.sh` 16/16 pass. Previously no Rust consumer of fixtures; now `cross_crate.rs` builds all 8 good fixtures. L: fixture README says `missing_child` needs `--ignore-unknown-modules` from the frontend; `SlangConfig::argv` already adds it and a second copy makes slang error out ("more than one value provided"). |

## Cross-task observations
- M (T2c/T1d in flight, not rated): `Design::resolve` gen_path matching (T2b proposal) is exercised in `cross_crate.rs` only by depth of visited nets, not by path string; re-check once T1d lands.
- L: layout 500-node timing is noisy (55-100 ms median on WSL); budget 200 ms keeps >2x margin.
- Not reviewed (not DONE): T1d, T2c, T2d, T5*, T6*.
