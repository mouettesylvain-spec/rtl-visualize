# 03 Frontend / slang (CONTRACT)  _(owner: frontend-engineer · status: DRAFT v0, spike validated)_
## Spike result (slang 11.0.405, `tests/fixtures/hier.sv`)
- `slang f.sv --top mid -G N=5 --ast-json out.json --ast-json-source-info` elaborates a sub-block **standalone** with parameter overrides. ✔
- JSON: `design.members[Instance].body.members` has `Parameter` (with `value`, `isPort`, `source_file/line/column`), `Port`, `Net`, `Variable`,
  `ContinuousAssign`, `GenerateBlockArray`, nested `Instance`s. ✔
- Resolved parameter values and source locations are present. ✔
## Strategy
1. Discover modules: `slang --top X` per definition (or one pass listing definitions via `definitions` in JSON).
2. Build bottom-up: for each module, elaborate standalone with `-G` for the param set requested by parents.
   Child instances inside are *not* expanded into this DB (take `definition` + param values → ChildRef).
3. Top-down param discovery: run slang once on the true top to enumerate (def, params) pairs actually used; then build each unique pair.
4. Cache: skip rebuild when ModuleKey exists.
## Risks / to verify next
- Do non-top elaborations produce full instance-body JSON for child instances (we want to avoid duplicate work)? Use `--ast-json-scope`? check.
- Interfaces, modports, packages, `bind`, multi-file filelists (`-f`), defines/incdirs pass-through.
- JSON size on big designs → consider streaming parse (serde_json + `RawValue` / simd-json).

## Signal-level mapping (v1)
- `Net`/`Variable`/`Port` members -> `nets`/`ports`; types (struct/enum/array/interface+modport) -> `TypeRef`.
- Instance port connections: slang gives `connections`/expressions; reduce `NamedValue`, `ElementSelect`, `RangeSelect`, `Concatenation` to `(NetId, msb, lsb)` slices; unsupported expressions -> `slices=[]` + `complex_expr_str` flag (never dropped silently).
- `ContinuousAssign`/`always*` -> driver edges at net granularity.
- Generate blocks: instances keep `gen_path` (e.g. `g[2].u`).
## Scale spike (before T2b is DONE)
Generate synthetic 100k-net module; measure JSON size/parse time; if >2 s use streaming parser. Record numbers in handoff.
## Required tests
Per-construct fixtures with golden ModuleDb dumps; slang-missing skip path; error diagnostics surfaced; filelist (-f), defines, incdirs pass-through.
