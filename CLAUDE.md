# rtl-visualize

Fast, modern SystemVerilog RTL visualizer. Rust workspace (wgpu + egui), slang frontend,
hierarchical per-module database, layered 2.5D semantic-zoom view.
Slang binary: `slang` on PATH (or `/usr/local/bin/slang`); override with `RTLV_SLANG`.

## Repo map
- `docs/00-vision.md` … `07-testing.md` — specs. `02`–`06` are **contracts** (source of truth).
- `docs/decisions/` — ADRs. Changing a contract requires a new ADR.
- `docs/tasks/BOARD.md` — task list (orchestrator-owned). `docs/tasks/T-xxx.md` — one brief per task.
- `docs/handoffs/` — worker → orchestrator/worker notes.
- `crates/rtlv-{db,frontend,heur,layout,render,app,cli}` — one owner agent each (see `.claude/agents/`).
- `tests/fixtures/` — tiny SV designs.

## Agentic workflow rules
1. Main session = orchestrator. Reads only CLAUDE.md, BOARD.md, handoffs, contracts. Never implementation code.
2. Worker gets: its task brief + the contracts it cites + its crate. Nothing else. Do not read other crates.
3. Crates talk only through `rtlv-db` types and the contract docs. No importing another crate's internals.
4. Need a contract change? Write `docs/handoffs/<task>-proposal.md` and STOP. Orchestrator decides, updates contract + ADR.
5. A task is done when: ALL tests listed in the brief's Tests section exist and pass (no feature without tests); acceptance criteria in the brief pass, `cargo fmt`, `cargo clippy -D warnings`,
   `cargo test` are green, and `docs/handoffs/<task>.md` exists (≤20 lines: API added, assumptions, open issues).
6. Only edit files listed under "Owns" in your brief. Update BOARD.md status only if you are the orchestrator.
7. Keep context small: read docs by section, prefer grep over whole-file reads.

## Commands
`scripts/check.sh` (fmt+clippy+test) · `cargo build --workspace` · `cargo test --workspace` · `cargo clippy --workspace -- -D warnings`
