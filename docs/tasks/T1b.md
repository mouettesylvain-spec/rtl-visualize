# T1b rtlv-db: Design loader, link, inverse indices, trace
**Owner:** db-engineer · **Owns:** `crates/rtlv-db/**` · **Depends:** T1 · **Contracts:** 02
Goal: `Design::open(index.json)`, lazy per-module load, `resolve(instance_path)`, lazily built inverse indices (net→loads/connections),
memoized `port→net` summaries, `trace(net)` across hierarchy. Unresolved children handled.
Tests: link of 3-level fixture, lazy-load count assertions, trace correctness across levels incl. bit slices, unresolved child, trace <100 ms on synthetic 1k-instance design, property: trace(driver) ∋ every load reachable by brute-force flatten.
