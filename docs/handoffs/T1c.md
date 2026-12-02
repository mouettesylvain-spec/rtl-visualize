# T1c handoff: rtlv-db flow edges (SCHEMA_VERSION = 2)
**API added (additive)**
- `enum FlowKind { Assign, ProcessComb, ProcessSeq }`; `struct FlowEdge { src: NetSlice, dst: NetSlice, kind, ordinal: u32 }`; `ModuleDb.flow_edges` (sorted by src net), `ModuleDb::flows_from(net)`.
- Builder (exact):
  `ModuleDbBuilder::add_flow(&mut self, src: &[NetSlice], dst: &[NetSlice], kind: FlowKind, ordinal: u32)`
  Emits one edge per (src slice, dst slice) pair. `ordinal` = same per-module ordinal as `add_driver` Assign/Process target.
- `Design::trace_with(&HierPath, NetId, Option<(lsb,msb)>, TraceOptions{through_seq: bool}) -> Trace`; `TraceOptions::default()` = through_seq true. `trace(..)` unchanged (== defaults).
- `debug_dump` prints `flow nX[m:l] -> nY[m:l] Kind #ord` lines.
**Semantics**
- Edges are followed forward only (src -> dst) within a module, then onward through ports/connections as before. ProcessSeq edges skipped when through_seq=false.
- Mapping: if src and dst slice have equal length it is positional (lsb->lsb; `assign y[3:0]=a[7:4]` maps a[7:4]->y[3:0]); otherwise any overlap with src reaches ALL of dst. So for `y = a & b` call `add_flow(&[a_full, b_full], &[y_full], Assign, ord)`; for width-mismatched (reductions, replication) pass the natural slices and get coarse behaviour.
- Slices are given msb/lsb inclusive; the frontend should still also emit `add_driver` for dst nets (trace reports drivers from the driver table).
**Open issues**: no new EndpointKind (assign/process loads are not reported as endpoints, only followed). v1 files rejected via SchemaMismatch.
