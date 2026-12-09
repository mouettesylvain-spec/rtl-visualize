//! Builder for [`ModuleDb`]. Ids passed in must come from the same builder
//! (misuse panics; this is a programmer-facing API).

use std::collections::HashMap;

use crate::hash::{InterfaceHash, InterfaceInputs, ModuleKey};
use crate::model::*;

pub struct ModuleDbBuilder {
    strings: Vec<String>,
    lookup: HashMap<String, StrId>,
    def_name: StrId,
    source_file: StrId,
    slang_version: StrId,
    line_start: u32,
    line_end: u32,
    source_hash: [u8; 32],
    params: Vec<Param>,
    types: Vec<TypeDef>,
    ports: Vec<Port>,
    nets: Vec<Net>,
    instances: Vec<Instance>,
    connections: Vec<Connection>,
    conn_slices: Vec<NetSlice>,
    drivers: Vec<Driver>,
    flow_edges: Vec<FlowEdge>,
    unresolved_conns: Vec<UnresolvedConnection>,
    connection_flags: Vec<ConnectionFlag>,
    const_ties: Vec<ConstTie>,
    references: Vec<Reference>,
    references_complete: bool,
    iface_members: HashMap<(InstId, StrId), NetId>,
}

impl ModuleDbBuilder {
    pub fn new(def_name: &str) -> Self {
        let mut b = ModuleDbBuilder {
            strings: Vec::new(),
            lookup: HashMap::new(),
            def_name: StrId(0),
            source_file: StrId(0),
            slang_version: StrId(0),
            line_start: 0,
            line_end: 0,
            source_hash: [0; 32],
            params: Vec::new(),
            types: Vec::new(),
            ports: Vec::new(),
            nets: Vec::new(),
            instances: Vec::new(),
            connections: Vec::new(),
            conn_slices: Vec::new(),
            drivers: Vec::new(),
            flow_edges: Vec::new(),
            unresolved_conns: Vec::new(),
            connection_flags: Vec::new(),
            const_ties: Vec::new(),
            references: Vec::new(),
            references_complete: false,
            iface_members: HashMap::new(),
        };
        b.intern(""); // StrId(0) == ""
        b.def_name = b.intern(def_name);
        b
    }

    /// Intern a string (deduplicated).
    pub fn intern(&mut self, s: &str) -> StrId {
        if let Some(&id) = self.lookup.get(s) {
            return id;
        }
        let id = StrId(self.strings.len() as u32);
        self.strings.push(s.to_owned());
        self.lookup.insert(s.to_owned(), id);
        id
    }

    pub fn set_source(&mut self, file: &str, line_start: u32, line_end: u32) -> &mut Self {
        self.source_file = self.intern(file);
        self.line_start = line_start;
        self.line_end = line_end;
        self
    }

    pub fn set_slang_version(&mut self, v: &str) -> &mut Self {
        self.slang_version = self.intern(v);
        self
    }

    /// blake3 of the module's source content (see [`crate::hash_source`]).
    pub fn set_source_hash(&mut self, h: [u8; 32]) -> &mut Self {
        self.source_hash = h;
        self
    }

    pub fn loc(&mut self, file: &str, line: u32, col: u32) -> Loc {
        Loc {
            file: self.intern(file),
            line,
            col,
        }
    }

    pub fn add_type(&mut self, t: TypeDef) -> TypeId {
        let n = self.types.len() as u32;
        let check = |id: TypeId| assert!(id.0 < n, "type reference must be to an earlier type");
        match &t {
            TypeDef::PackedStruct { fields } => fields.iter().for_each(|f| check(f.ty)),
            TypeDef::UnpackedArray { elem, .. } => check(*elem),
            TypeDef::Enum { base, .. } => check(*base),
            TypeDef::Scalar { .. } | TypeDef::Interface { .. } => {}
        }
        self.types.push(t);
        TypeId(n)
    }

    pub fn scalar(&mut self, width: u32, signed: bool) -> TypeId {
        self.add_type(TypeDef::Scalar { width, signed })
    }

    pub fn add_param(
        &mut self,
        name: &str,
        kind: ParamKind,
        ty: TypeId,
        value_str: &str,
        is_overridden: bool,
    ) {
        let (name, value_str) = (self.intern(name), self.intern(value_str));
        self.params.push(Param {
            name,
            kind,
            ty,
            value_str,
            is_overridden,
        });
    }

    pub fn add_net(
        &mut self,
        name: &str,
        ty: TypeId,
        width: u32,
        kind: NetKind,
        loc: Loc,
    ) -> NetId {
        let name = self.intern(name);
        self.nets.push(Net {
            name,
            ty,
            width,
            kind,
            loc,
        });
        NetId(self.nets.len() as u32 - 1)
    }

    /// Net standing for member `member` (text as written after the instance, e.g.
    /// `debug_req` or `s.f`) of the sibling interface instance `inst` (schema v8, ADR-0014).
    /// Kind [`NetKind::IfaceMember`], name `<inst gen_path or name>.<member>`, width derived
    /// from `ty` (see [`ModuleDbBuilder::type_width`]). Deduplicated per `(inst, member)`:
    /// later calls return the first net unchanged (type and loc of the first use).
    pub fn add_iface_member_net(
        &mut self,
        inst: InstId,
        member: &str,
        ty: TypeId,
        loc: Loc,
    ) -> NetId {
        let width = self.type_width(ty);
        self.add_iface_member_net_width(inst, member, ty, width, loc)
    }

    /// [`ModuleDbBuilder::add_iface_member_net`] with an explicit width.
    pub fn add_iface_member_net_width(
        &mut self,
        inst: InstId,
        member: &str,
        ty: TypeId,
        width: u32,
        loc: Loc,
    ) -> NetId {
        assert!(inst.idx() < self.instances.len(), "instance must exist");
        let member = self.intern(member);
        if let Some(&n) = self.iface_members.get(&(inst, member)) {
            return n;
        }
        let i = &self.instances[inst.idx()];
        let base = if i.gen_path != StrId(0) {
            i.gen_path
        } else {
            i.name
        };
        let name = format!(
            "{}.{}",
            self.strings[base.idx()],
            self.strings[member.idx()]
        );
        let n = self.add_net(&name, ty, width, NetKind::IfaceMember { inst, member }, loc);
        self.iface_members.insert((inst, member), n);
        n
    }

    /// Bit width of a type: scalar width, packed struct `max(msb) + 1`, enum base width,
    /// unpacked array `len * elem`, interface 1.
    pub fn type_width(&self, ty: TypeId) -> u32 {
        match &self.types[ty.idx()] {
            TypeDef::Scalar { width, .. } => *width,
            TypeDef::PackedStruct { fields } => fields
                .iter()
                .map(|f| f.msb.max(f.lsb) + 1)
                .max()
                .unwrap_or(0),
            TypeDef::UnpackedArray { elem, len } => len.saturating_mul(self.type_width(*elem)),
            TypeDef::Enum { base, .. } => self.type_width(*base),
            TypeDef::Interface { .. } => 1,
        }
    }

    pub fn add_port(
        &mut self,
        name: &str,
        dir: PortDir,
        ty: TypeId,
        net: NetId,
        loc: Loc,
    ) -> PortId {
        assert!(net.idx() < self.nets.len(), "port net must exist");
        let name = self.intern(name);
        self.ports.push(Port {
            name,
            dir,
            ty,
            net,
            loc,
        });
        PortId(self.ports.len() as u32 - 1)
    }

    pub fn add_instance(
        &mut self,
        name: &str,
        child: ChildRef,
        params_override: &[(&str, &str)],
        gen_path: &str,
        loc: Loc,
    ) -> InstId {
        let name = self.intern(name);
        let gen_path = self.intern(gen_path);
        let params_override = params_override
            .iter()
            .map(|(n, v)| ParamOverride {
                name: self.intern(n),
                value_str: self.intern(v),
            })
            .collect();
        self.instances.push(Instance {
            name,
            child,
            params_override,
            gen_path,
            loc,
        });
        InstId(self.instances.len() as u32 - 1)
    }

    /// Connect a child port to a list of net slices (ranges, never per-bit).
    pub fn connect(&mut self, inst: InstId, child_port: PortId, slices: &[NetSlice]) {
        assert!(inst.idx() < self.instances.len(), "instance must exist");
        let slice_start = self.conn_slices.len() as u32;
        self.conn_slices.extend_from_slice(slices);
        self.connections.push(Connection {
            inst,
            child_port,
            slice_start,
            slice_len: slices.len() as u32,
        });
    }

    /// Connect a port (by name) of an instance with an unresolved child.
    pub fn connect_unresolved(
        &mut self,
        inst: InstId,
        port_name: &str,
        dir_hint: Option<PortDir>,
        slices: &[NetSlice],
    ) {
        assert!(inst.idx() < self.instances.len(), "instance must exist");
        let port_name = self.intern(port_name);
        let slice_start = self.conn_slices.len() as u32;
        self.conn_slices.extend_from_slice(slices);
        self.unresolved_conns.push(UnresolvedConnection {
            inst,
            port_name,
            dir_hint,
            slice_start,
            slice_len: slices.len() as u32,
        });
    }

    /// Flag the connection of child port `child_port` of `inst` (e.g. complex expression).
    pub fn add_connection_flag(
        &mut self,
        inst: InstId,
        child_port: &str,
        kind: ConnFlagKind,
        text: &str,
        loc: Loc,
    ) {
        assert!(inst.idx() < self.instances.len(), "instance must exist");
        let (child_port, text) = (self.intern(child_port), self.intern(text));
        self.connection_flags.push(ConnectionFlag {
            inst,
            child_port,
            kind,
            text,
            loc,
        });
    }

    /// Record that port `port_name` of `inst` is tied to a constant: its bits not covered by
    /// connection slices are driven, not open.
    pub fn add_const_tie(&mut self, inst: InstId, port_name: &str, text: &str, loc: Loc) {
        assert!(inst.idx() < self.instances.len(), "instance must exist");
        let (port, text) = (self.intern(port_name), self.intern(text));
        self.const_ties.push(ConstTie {
            inst,
            port,
            text,
            loc,
        });
    }

    pub fn span(
        &mut self,
        file: &str,
        line: u32,
        col: u32,
        end_line: u32,
        end_col: u32,
    ) -> SrcSpan {
        SrcSpan {
            file: self.intern(file),
            line,
            col,
            end_line,
            end_col,
        }
    }

    /// [`RefOwner::Pin`] for port `port_name` of `inst`.
    pub fn pin_owner(&mut self, inst: InstId, port_name: &str) -> RefOwner {
        assert!(inst.idx() < self.instances.len(), "instance must exist");
        RefOwner::Pin {
            inst,
            port: self.intern(port_name),
        }
    }

    /// Record one textual use of `net[msb:lsb]` (one call per use, no de-duplication).
    pub fn add_reference(
        &mut self,
        net: NetId,
        msb: u32,
        lsb: u32,
        role: RefRole,
        owner: RefOwner,
        span: SrcSpan,
    ) {
        assert!(net.idx() < self.nets.len(), "reference net must exist");
        self.references.push(Reference {
            net,
            msb,
            lsb,
            role,
            owner,
            span,
        });
    }

    /// Declare that all uses and constant tie-offs of this module have been recorded.
    /// Without this call [`crate::Design::connectivity`] answers `Unknown`.
    pub fn set_references_complete(&mut self) -> &mut Self {
        self.references_complete = true;
        self
    }

    pub fn add_driver(&mut self, net: NetId, kind: DriverKind, target: u32, msb: u32, lsb: u32) {
        assert!(net.idx() < self.nets.len(), "driver net must exist");
        self.drivers.push(Driver {
            net,
            kind,
            target,
            msb,
            lsb,
        });
    }

    /// Record that every `src` slice flows into every `dst` slice through assign/process
    /// `ordinal` (one [`FlowEdge`] per pair). Slices are MSB-first ranges of existing nets.
    pub fn add_flow(&mut self, src: &[NetSlice], dst: &[NetSlice], kind: FlowKind, ordinal: u32) {
        for s in src.iter().chain(dst) {
            assert!(s.net.idx() < self.nets.len(), "flow net must exist");
        }
        for &s in src {
            for &d in dst {
                self.flow_edges.push(FlowEdge {
                    src: s,
                    dst: d,
                    kind,
                    ordinal,
                });
            }
        }
    }

    /// Finish: computes the interface hash and module key.
    pub fn build(mut self) -> ModuleDb {
        let interface_hash = InterfaceHash::compute(&InterfaceInputs {
            strings: &self.strings,
            types: &self.types,
            ports: self
                .ports
                .iter()
                .map(|p| (p.name, p.dir as u32, p.ty, self.nets[p.net.idx()].width))
                .collect(),
            params: self.params.iter().map(|p| (p.name, p.kind, p.ty)).collect(),
        });

        let s = |id: StrId| self.strings[id.idx()].as_str();
        let params: Vec<(&str, &str)> = self
            .params
            .iter()
            .map(|p| (s(p.name), s(p.value_str)))
            .collect();
        let child_hashes: Vec<InterfaceHash> = self
            .instances
            .iter()
            .filter_map(|i| match i.child {
                ChildRef::Resolved { interface_hash, .. } => Some(interface_hash),
                ChildRef::Unresolved { .. } => None,
            })
            .collect();
        let key = ModuleKey::compute(s(self.def_name), &params, &self.source_hash, &child_hashes);

        self.drivers.sort_by_key(|d| d.net); // stable
        self.flow_edges.sort_by_key(|e| e.src.net); // stable

        ModuleDb {
            meta: Meta {
                schema_version: crate::SCHEMA_VERSION,
                key,
                interface_hash,
                def_name: self.def_name,
                source_file: self.source_file,
                line_start: self.line_start,
                line_end: self.line_end,
                slang_version: self.slang_version,
                source_hash: self.source_hash,
            },
            strings: self.strings,
            params: self.params,
            types: self.types,
            ports: self.ports,
            nets: self.nets,
            instances: self.instances,
            connections: self.connections,
            conn_slices: self.conn_slices,
            drivers: self.drivers,
            flow_edges: self.flow_edges,
            unresolved_conns: self.unresolved_conns,
            connection_flags: self.connection_flags,
            const_ties: self.const_ties,
            references: self.references,
            references_complete: self.references_complete,
        }
    }
}
