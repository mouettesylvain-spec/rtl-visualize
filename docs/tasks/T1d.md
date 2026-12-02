# T1d rtlv-db: schema v3 (resolve fix, connection flags, unresolved connections)
**Owner:** db-engineer · **Owns:** `crates/rtlv-db/**`, `docs/handoffs/T1d.md` · **Depends:** T1c, T2b-proposal · **Contracts:** 02 (v1.2 bullet), `docs/handoffs/T2b-proposal.md`
Implement the three items from doc 02 v1.2 (details in the proposal). Additive API; bump SCHEMA_VERSION to 3. Do NOT edit other crates (frontend will adopt in T2d; note the exact new signatures in the handoff).
Tests: resolve of `top.u_mid.g[1].u` and `top.u_mid.g[1].u.<child>`; ambiguity/back-compat for plain names; flags round-trip proptest + golden; connect_unresolved round-trip and trace stops with Unresolved{inst, port_name}; v2 files rejected; existing tests still green (update goldens only for the version bump).
