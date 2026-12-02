# T1d handoff: rtlv-db schema v3 (SCHEMA_VERSION = 3)
**New API (additive except one noted)**
- `ModuleDbBuilder::connect_unresolved(&mut self, inst: InstId, port_name: &str, dir_hint: Option<PortDir>, slices: &[NetSlice])`
- `ModuleDbBuilder::add_connection_flag(&mut self, inst: InstId, child_port: &str, kind: ConnFlagKind, text: &str, loc: Loc)`
- Types: `enum ConnFlagKind { ComplexExpr, DynamicIndex, InterfaceConnection }`; `ConnectionFlag { inst, child_port: StrId (port NAME), kind, text: StrId, loc }`; `UnresolvedConnection { inst, port_name: StrId, dir_hint: Option<PortDir>, slice_start, slice_len }` (slices in shared `conn_slices`).
- `ModuleDb.unresolved_conns`, `ModuleDb.connection_flags`; `ModuleDb::unresolved_slices(&c)`, `ModuleDb::flags_of(inst)`; `ModuleIndex::net_unresolved_connections(net)`.
- `debug_dump` prints `uconn` and `cflag` lines.
**BREAKING (only one)**: `EndpointKind::Unresolved { inst }` is now `Unresolved { inst, port_name: String }`. Patterns need `{ inst, .. }`. `port_name` is empty for the old path (`connect` with a PortId on an unresolved child). Unresolved endpoints land in `Trace.unresolved` (bit range in child-port bits; dir_hint is stored but not used by trace).
**resolve**: labels per instance are `name`, `gen_path` (includes name, e.g. `g[1].u`), and legacy `gen_path.name`. Candidates are tried non-legacy first (longest first), then legacy, with backtracking, so `top.u_mid.g[1].u.u` = child `u` of generate instance `g[1].u`.
**Frontend (T2d) to do**: replace the out-of-band `ModuleReport` ComplexExpr/DynamicIndex/InterfaceConnection items with `add_connection_flag`; call `connect_unresolved` for ghost instances' ports; can now `resolve` by gen_path.
**Tests**: tests/t1d_v3.rs (resolve cases, unresolved round-trip + trace + golden snapshot, flags proptest, v2 rejected). t1c `v1_file_rejected` updated to expect SCHEMA_VERSION. Existing golden unchanged.
