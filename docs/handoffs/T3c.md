# T3c handoff: global nets, parallel edges, pass-through (rtlv-heur)
**API** (`rtlv_heur`, files `src/globals.rs`, `src/edges.rs`, `tests/t3c.rs`):
- `GlobalOptions{k, name_regexes}` (Default: k=16, patterns clk/clock, rst/arst/reset, `scan_*`; case-insens, token-bounded so `first` != rst), `find_global_nets(&ModuleDb,&GlobalOptions)->Vec<NetId>` (ascending; invalid regexes ignored), `try_find_global_nets` (returns regex error).
- Fanout = distinct instances connected to the net via `connections`; global if `> k` or name matches.
- `rails(db,&globals)->Vec<Rail{net,insts}>`: lossless record of hidden nets (restore = re-add).
- `merge_parallel_edges(db)` (default opts), `_with(db,&opts)`, `_excluding(db,&BTreeSet<NetId>)` -> `Vec<InstanceEdge{a,b,count,nets}>`, a<b, sorted by (a,b), nets ascending.
**Semantics**: per non-global net a star, no clique blowup: anchor = lowest-id instance with an `InstanceOutput` driver on the net, else lowest-id instance on it; each other instance adds count 1 to edge (anchor,inst). So sum(count) = sum over non-global nets of (distinct insts - 1). Edges are undirected (direction is not exposed). Module-port-only nets create no edges.
- `pass_through_chains(db,&[Forward{dst,src}])->Vec<PassChain{rep,members}>`: schema v1 has no assign-source info, so caller supplies forwards (from v2 flow edges later). dst must be `NetKind::Wire` with exactly one `Assign` driver; conflicting forwards and cycles are dropped; rep = chain root; sorted by rep.
**Open**: nothing depends on v2 yet; wire flow edges into `Forward` once available. Bus-style edges (b-c on a shared net) are not materialized by the star rule.
**Tests**: hand-built mini_riscv-like DB (golden snap `tests/snapshots/t3c__clk_rst_detected_and_edges_merged.snap`), K boundary, regexes, rails, pass-through, 10k-inst perf (2s debug / 100ms release), proptest (count oracle, ordering, shuffle determinism). fmt/clippy -D warnings/tests pass.
Note: lib.rs got a trailing appended block (`mod edges; mod globals; pub use ...`); I ran `cargo fmt -p rtlv-heur`, which may have touched T3b files' formatting.
