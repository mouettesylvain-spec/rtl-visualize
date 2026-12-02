# T3a heur: core view model + conventions engine
**Owner:** heuristics-engineer · **Owns:** `crates/rtlv-heur/**`, `docs/handoffs/T3a.md` · **Depends:** T1 (use `docs/handoffs/T1.md`; build test inputs with `ModuleDbBuilder`) · **Contracts:** 02, 04
## Goal
(1) `BundledView` model: for a `ModuleDb`, the module's ports presented as `PortItem::{Single, Bundle}` where a Bundle has name, kind, role (master/slave/mixed), members (PortIds, in original order), `incomplete` flag, origin rule, and `expand()` returning members. (2) The conventions engine: TOML parsing/validation/layering, `RegexSet` matching, grouping, conflict resolution.
## Scope
- `ConventionSet::from_toml(str)`, layering `merge(presets, user, workspace)` with priority, schema_version=1, errors with line info (`toml` crate with spans), unknown keys -> warnings list.
- Rule semantics exactly per doc 04: `match` regex with named captures `pfx`/`sig`, `group_by`, `min_members`, `required`, `roles`, `color`; signal in at most one bundle; priority user>preset; ties -> larger member set; deterministic output order.
- `build_view(&ModuleDb, &ConventionSet, &ViewOptions) -> BundledView` with `ViewOptions{ apply_conventions, expand_all }`; `expand_all` yields raw ports (identity view).
- Ship ONE built-in preset file (`presets/apb.toml`) as a proof, embedded with `include_str!`; the rest comes in T3b.
- Cache key: `ConventionSet::fingerprint()` (blake3) so callers can cache views per (ModuleKey, fingerprint).
## Acceptance
- APB fixture-like module built by `ModuleDbBuilder` with ports `u0_psel,u0_penable,u0_pnse,u0_paddr,u0_pwdata,u0_prdata,u0_pready` and `u1_psel,u1_penable` -> bundle `u0` (APB, complete w/ required sel+enable... per rule) and `u1` flagged incomplete or not bundled per `min_members`; unrelated ports (`clk`,`rst_n`,`pselect_mode`) untouched.
- `expand(collapse(x)) == x` holds (member set and order).
## Tests (required)
proptest: random port-name sets -> every port in exactly one item, losslessness, determinism (shuffle input -> same bundles), idempotence. Unit: each regex capture case, near-miss names not bundling, min_members, required/incomplete, role/direction derivation, layering priority & tie-breaks, invalid regex/TOML/schema_version errors, unknown-key warnings, fingerprint changes iff rules change. Golden (`insta`) of the bundled view for the APB example. Perf: 10k ports < 50 ms (timed test with generous release/debug-aware threshold).
## Out of scope
Struct/interface collapse, global-net hiding, parallel edges (T3b/T3c); other presets.
## Handoff
`docs/handoffs/T3a.md` ≤20 lines: public API, TOML schema as implemented, deviations.
