# T2a frontend: slang runner + module/param discovery
**Owner:** frontend-engineer · **Owns:** `crates/rtlv-frontend/**`, `docs/handoffs/T2a.md` · **Depends:** T1 (read `docs/handoffs/T1.md` for types; do not read rtlv-db source unless needed) · **Contracts:** 02, 03
## Goal
A `SlangRunner` that invokes slang robustly and a discovery pass that, given a filelist/sources and a top, returns every unique (definition, resolved parameter set) actually used, with its source file/line and parent->child edges. No DB writing yet (T2b).
## Scope
- Slang binary resolution: `RTLV_SLANG` env, else `/mnt/d/visualizer/slang/build/bin/slang`, else `slang` on PATH; version captured; clear error if missing.
- `SlangConfig { files, filelists(-f), incdirs, defines, top, param_overrides(-G), extra_args }` -> argv builder (unit-testable without running slang).
- `run_ast_json(config) -> AstJson` (temp file in a private temp dir, `--ast-json --ast-json-source-info`), capturing diagnostics (parse slang's text output into `Diagnostic{severity,file,line,msg}`); non-zero exit with errors -> `FrontendError::Slang{diagnostics}`.
- `discover(config) -> Discovery { modules: Vec<ModuleSpec{def_name, params: Vec<(name,value)>, source_file, line}>, edges: Vec<(parent_idx, inst_name, gen_path, child_idx)>, unresolved: Vec<String> }`, de-duplicated by (def, params).
- Use serde_json with typed structs only for fields needed (keep tolerant of unknown fields).
## Acceptance
- On `tests/fixtures/hier.sv` top `top`: modules = top, mid(N=3,W=16), leaf(W=16); edges correct incl. gen_path `g[0].u..g[2].u`.
- Missing child module reported in `unresolved` (use `--ignore-unknown-modules`).
- Diagnostics from a broken file surface as typed error with file:line.
## Tests (required)
Unit: argv builder (every option), diagnostic text parser (error/warning/note, multi-line), env/path resolution order (inject env via parameter, don't mutate process env). Integration vs real slang (skip with explicit message if absent): hier.sv discovery golden (`insta`), param override via -G, missing child, syntax error, nonexistent file, duplicate (def,params) dedup. If fixtures from T7a exist under tests/fixtures/*/ use them additionally (don't edit them).
## Handoff
`docs/handoffs/T2a.md` ≤20 lines: API, JSON fields relied on, slang quirks found.
