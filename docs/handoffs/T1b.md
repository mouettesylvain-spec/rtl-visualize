# T1b handoff: rtlv-db design loader, link, indices, trace
**API added (additive; T1 API untouched except `DriverKind` gained Hash/Ord and `ModuleKey/InterfaceHash::from_hex`)**
- `DesignIndex{schema_version, slang_version, roots:[RootEntry{name,key hex}]}` with `new/write_to/read`; layout `<dir>/index.json` + `<dir>/<key hex>.rtlvdb` (`module_file(dir,&key)`). Frontend should write modules and index this way.
- `Design::open(index.json)` (loads nothing), `roots()`, `module(key)`, `module_index(key)`, `resolve("top.u1.u2") -> Resolved{hier: HierPath{root,insts}, target: Module(key)|Unresolved{def_name}}`, `module_chain`, `path_string`, `load_count()`/`cached_count()`. Thread-safe cache; missing/corrupt child file -> `DesignError`.
- `ModuleIndex` (lazy, memory only): `net_connections(net)->[NetConn{conn,slice,offset}]`, `net_ports`, `inst_connections`, memoized `port_summary(port)->{net,width,dir}`.
- `Design::trace(&HierPath, NetId, Option<(lsb,msb)>) -> Trace{drivers, loads, unresolved, nets}`; endpoints carry `hier`, `EndpointKind::{Driver, RootPort, InstancePin{inst,port}, Unresolved{inst}}` and bit range. Walks up through ports and down through connections, bit-range accurate, loop-safe, only touched modules are loaded.
**Assumptions (frontend must match)**
- `Connection` slices are MSB-first (concatenation order); the last slice maps to child-port bit 0. Port bit i == bit i of `port.net`; net ranges treated as plain 0-based integers.
- InstancePin range is in child-port bits; InstancePin is reported for Input/InOut child ports, RootPort for the design root's ports. `Driver::InstanceOutput`/`Port` table entries are not used for tracing (connections and ports are authoritative); Assign/Process drivers are reported.
- Instance path matches `name` or `gen_path.name`; first segment is the root name from index.json.
**Open issues**
- Schema v1 stores no assign/process load-side edges, so trace stops at assign/process; a net feeding only an `assign` has no recorded load. Needs a schema addition (net->net summary edges) if cross-assign tracing is wanted; no change made.
- Unresolved children: direction unknown, listed in `Trace.unresolved` and not descended.
- Tests: tests/t1b_design.rs (link, lazy counts, bit-slice trace, unresolved, 1k-instance <100 ms, proptest trace == brute-force union-find flatten).
