# 02 DB schema (CONTRACT)  _(owner: db-engineer/orchestrator · status: v1)_
## Unit
`ModuleDb` = one *unique* module specialization: (definition name, resolved parameter set).
`ModuleKey = blake3(def_name, sorted params, source content hash)`; `InterfaceHash = blake3(ports: name,dir,type,width, params exposed)`.
## Contents (columnar, per module)
- `meta`: schema_version, key, interface_hash, def_name, source_file, line range, slang version.
- `strings`: interned string table; all names are `StrId(u32)`.
- `params`: [{name, kind(param|localparam), type, value_str, is_overridden}]
- `types`: `TypeRef` table: scalar{width,signed} | packed_struct{fields:[(StrId,TypeRef,msb,lsb)]} | unpacked_array | enum | interface{def,modport}.
- `ports`: [{id, name, dir, type: TypeRef, net: NetId, loc}]
- `nets`: [{id, name, type: TypeRef, width, kind(wire|reg|port|param-derived), loc}]
- `instances`: [{id, name, child: ChildRef, params_override, gen_path, loc}]
- `connections`: [{inst, child_port: PortId, slices: [(NetId, msb, lsb)]}] — ranges, **never per-bit edges**.
- `drivers`: per-net `{kind: port|instance_output|assign|process, ref, bit_range}` ; loads derived by inverse index built on load.
- `ChildRef = Resolved{key, interface_hash} | Unresolved{def_name}`.
- Expressions are not stored; only net-level dependencies of assigns/processes (driver->load summary edges).
## Efficiency rules
- Ids are dense u32; tables are struct-of-arrays; rkyv zero-copy archive + zstd; mmap on open, per-module lazy load.
- Signal trace across hierarchy resolves lazily via per-module memoized `port -> internal net` summaries (no global flatten).
- Inverse indices (net->loads, net->connections) built lazily and cached in memory only.
## Linking / invalidation
`ModuleKey = blake3(def_name, sorted params, source content hash, child interface hashes)`; `InterfaceHash = blake3(ports: name,dir,type,width)`.
Parent rebuilt iff its sources change OR a child's `interface_hash` changes. Child internals changing never touches parent.
`Design` = root key + lazy loader; instance paths resolved on demand.
Live builds publish immutable generation directories with the same file format (ADR-0009).
## File format
`<key>.rtlvdb` (rkyv+zstd) and `index.json` (root keys, slang version, schema_version). Schema bumps invalidate cache automatically.
## Required tests (see 07)
round-trip proptest, hash stability, golden dumps, inverse-index correctness, mmap lazy-load, schema-version mismatch, corrupted file handling.

## Amendments (v1.1, ADR-0005)
- **Bit order:** `connections.slices` are MSB-first (concatenation order); the last slice maps to child-port bit 0. Port bit i == bit i of `port.net`. Net ranges are plain 0-based integers.
- **Output layout:** `<dir>/index.json` + `<dir>/<key hex>.rtlvdb` (`DesignIndex`, see handoffs/T1b.md).
- **Load edges (T1c, schema_version 2):** table `loads`: `{net, bit_lsb, bit_msb, kind: Assign|Process, target: ordinal}` plus per-assign/process `deps: [(src NetId, msb, lsb) -> (dst NetId, msb, lsb)]` summary edges (`flow_edges`: src slice -> dst slice, kind). Builder: `add_flow(src_slices, dst_slices, kind, ordinal)`. `trace` follows flow edges inside a module so signals are followed through combinational/sequential logic at net granularity (stops at flop boundaries only if requested via `TraceOptions{through_seq: bool}`, default true).
- **v1.2 (T1d, schema_version 3, from T2b proposals, ADR-0006):** (1) `Design::resolve` accepts `gen_path` (which already includes the instance name, e.g. `g[2].u`) as a path label, in addition to plain `name`; (2) table `connection_flags: [{inst, child_port, kind(ComplexExpr|DynamicIndex|InterfaceConnection), text: StrId, loc}]`; (3) `connect_unresolved(inst, port_name, dir_hint, slices)` + trace endpoint `Unresolved{inst, port_name}`; `line_end` may equal `line_start` (slang gives only the start line).

## Amendments (schema v4, ADR-0011)
Reference records per module and connectivity/reference queries; see ADR-0011.
Also: a constant tie-off table (`add_const_tie`) and a `references_complete` flag; `connectivity` returns Unknown unless the frontend set it. Drivers are attributed to nets through `Design::driver_sources`.

## Amendments (schema v5, ADR-0013)
- `TbDb` (one per build, `testbench.rtlvdb`, listed in `index.json`, absent without UVM): component classes {name, package, specialization text, base chain, kind, build/connect presence + `super` calls, children {member, index?, name Literal|Format(template, var)|Unknown(text), class, condition None|ActiveOnly|PassiveOnly|Other(text), multiplicity One|Loop{count?, var}, loc}, connections {port path, provider path, condition, loc} | Unknown(text), ports {name, family, role, item type text, builtin}, overrides {from, to, inst pattern?, loc}, config sets/gets (is_active, virtual interfaces), loc}; module-level config sets {module instance path, ctx, path pattern, field, value, value type, loc}; diagnostics. Strings interned; paths are segment lists (field | field[const] | field[loop var]).
- `resolve_testbench(&TbDb, test) -> ComponentTree` (rules in ADR-0013): nodes {path, name, class, declared class, kind, status Certain|Conditional(text)|Unknown(text), ports, loc}, edges {port path, provider path, family, flow Forward|Reverse, status}, vif bindings {component path, field, RTL instance path}, `tests()` listing test classes.
- `TopologyDump` (`rtlv-uvm-topology` v1 JSON, ADR-0013) parse with errors (never panic); `overlay(&ComponentTree, &TopologyDump)` -> per node/edge Confirmed|StaticOnly|RuntimeOnly|Internal (ADR-0013 rule) (+ run-time class if different); a dump alone builds a tree.
- Required tests: round trip, schema mismatch, resolve goldens for `uvm_apb` (both tests), override/inst override, is_active precedence, loop expansion known/unknown count, phase inheritance with/without `super`, lifted connections, overlay all three statuses and type difference, malformed dumps.
- **v7 (T45, ADR-0013 amendment):** per component class and phase (`build_phase`, `connect_phase`): `reaches_uvm_base: bool` (true when the phase, flattened or not, reaches the UVM base implementation through `super` calls). The resolver's is_active rule uses it. Golden updates in other crates follow the bump.
- **v8 (T49, ADR-0014):** net kind `IfaceMember{inst, member}` for uses of a sibling interface instance's member; builder `add_iface_member_net(inst, member text, type, loc) -> NetId` (dedups per (inst, member)); trace/references cross into the interface at the member; connectivity never flags these nets.
