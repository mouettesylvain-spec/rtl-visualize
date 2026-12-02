# T1c rtlv-db: flow edges (schema v2)
**Owner:** db-engineer · **Owns:** `crates/rtlv-db/**`, `docs/handoffs/T1c.md` · **Depends:** T1b · **Contracts:** 02 (Amendments v1.1)
Goal: add `flow_edges` table + `ModuleDbBuilder::add_flow`, bump `SCHEMA_VERSION` to 2, include in debug dump, make `Design::trace` follow flow edges within a module (`TraceOptions{through_seq}` default true; keep existing `trace` signature working, add `trace_with`). Additive API only; existing tests updated only where the schema bump forces it (goldens).
Acceptance: net that only feeds `assign y = a & b` traces to `y` (and onward up/down hierarchy); cycles terminate; bit ranges honored; v1 files rejected with SchemaMismatch.
Tests: round-trip proptest incl. flow edges; trace through chain of 3 assigns; slice-level (`assign y[3:0]=a[7:4]`); cycle; through_seq=false stops at Process(seq) edges; brute-force flatten property test extended with flow edges; 100k-edge write+open <1s.
Handoff: docs/handoffs/T1c.md ≤20 lines (exact builder signature for T2b).
