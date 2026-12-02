# T6b proposals (no contract or foreign-crate edits were made)
1. **rtlv-db: backward trace.** `Design::trace`/`trace_with` follow flow edges src->dst only, so from a net the list contains
   downstream loads but drivers are only those recorded on visited nets; the combinational/sequential cone feeding a net is not
   walked. Proposed: `TraceOptions { direction: Forward | Backward | Both }` (Backward follows `flow_edges` dst->src and up through
   connections); `trace backward` UI then becomes a toggle. T6b lists `Trace.drivers` only.
2. **rtlv-scene: trace seeds / endpoints.** `ModuleScene::trace` returns counts + ids only, and merged-edge groups (`layout.groups`) are
   `pub(crate)`, so the app cannot list endpoints when a merged (bundled) edge is clicked (highlight only). Proposed: add
   `Highlight.endpoints: Vec<(HierPath, EndpointKind, msb, lsb)>` or `ModuleScene::trace_seeds(id) -> Vec<(HierPath, NetId)>`.
3. **rtlv-render:** nothing needed; `set_highlight` is used as is (unverified on a display).
