//! Columnar data model of a single module specialization (contract 02).
//!
//! Row index == id: `PortId(i)` is `ModuleDb::ports[i]`, etc.

use rkyv::{Archive, Deserialize, Serialize};

use crate::hash::{InterfaceHash, ModuleKey};

macro_rules! dense_id {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(
            Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd,
            Ord, Default,
        )]
        pub struct $name(pub u32);
        impl $name {
            /// Index into the owning table.
            #[inline]
            pub fn idx(self) -> usize {
                self.0 as usize
            }
        }
    };
}

dense_id!(/// Interned string id. `StrId(0)` is always the empty string.
    StrId);
dense_id!(/// Index into `ModuleDb::nets`.
    NetId);
dense_id!(/// Index into `ModuleDb::ports`.
    PortId);
dense_id!(/// Index into `ModuleDb::instances`.
    InstId);
dense_id!(/// Index into `ModuleDb::types` (the `TypeRef` of the contract).
    TypeId);

/// Source location. `Loc::NONE` means unknown.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Loc {
    pub file: StrId,
    pub line: u32,
    pub col: u32,
}

impl Loc {
    pub const NONE: Loc = Loc {
        file: StrId(0),
        line: 0,
        col: 0,
    };
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub schema_version: u32,
    pub key: ModuleKey,
    pub interface_hash: InterfaceHash,
    pub def_name: StrId,
    pub source_file: StrId,
    pub line_start: u32,
    pub line_end: u32,
    pub slang_version: StrId,
    /// blake3 of the module's source content (input to `key`).
    pub source_hash: [u8; 32],
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Param,
    LocalParam,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: StrId,
    pub kind: ParamKind,
    pub ty: TypeId,
    pub value_str: StrId,
    pub is_overridden: bool,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct StructField {
    pub name: StrId,
    pub ty: TypeId,
    pub msb: u32,
    pub lsb: u32,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct EnumMember {
    pub name: StrId,
    pub value: i64,
}

/// Entry of the `TypeRef` table. Referenced types must have a smaller id (acyclic).
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum TypeDef {
    Scalar {
        width: u32,
        signed: bool,
    },
    PackedStruct {
        fields: Vec<StructField>,
    },
    UnpackedArray {
        elem: TypeId,
        len: u32,
    },
    Enum {
        base: TypeId,
        members: Vec<EnumMember>,
    },
    Interface {
        def: StrId,
        modport: Option<StrId>,
    },
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortDir {
    Input,
    Output,
    InOut,
    Ref,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub name: StrId,
    pub dir: PortDir,
    pub ty: TypeId,
    pub net: NetId,
    pub loc: Loc,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetKind {
    Wire,
    Reg,
    Port,
    ParamDerived,
    /// Use of member `member` (text as written, e.g. `debug_req` or `s.f`) of the sibling
    /// interface instance `inst` (schema v8, ADR-0014). Trace and references continue into
    /// the interface instance at its net named `member`.
    IfaceMember {
        inst: InstId,
        member: StrId,
    },
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Net {
    pub name: StrId,
    pub ty: TypeId,
    pub width: u32,
    pub kind: NetKind,
    pub loc: Loc,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildRef {
    Resolved {
        key: ModuleKey,
        interface_hash: InterfaceHash,
    },
    Unresolved {
        def_name: StrId,
    },
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ParamOverride {
    pub name: StrId,
    pub value_str: StrId,
}

#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub name: StrId,
    pub child: ChildRef,
    pub params_override: Vec<ParamOverride>,
    pub gen_path: StrId,
    pub loc: Loc,
}

/// A contiguous bit range of a net (inclusive `msb..=lsb`).
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetSlice {
    pub net: NetId,
    pub msb: u32,
    pub lsb: u32,
}

/// Connection of one child port; its slices live in `ModuleDb::conn_slices[start..start+len]`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connection {
    pub inst: InstId,
    pub child_port: PortId,
    pub slice_start: u32,
    pub slice_len: u32,
}

#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum DriverKind {
    Port,
    InstanceOutput,
    Assign,
    Process,
}

/// Driver of (a bit range of) a net. `target` is a `PortId`/`InstId` index for
/// `Port`/`InstanceOutput`, and an opaque per-module ordinal for `Assign`/`Process`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Driver {
    pub net: NetId,
    pub kind: DriverKind,
    pub target: u32,
    pub msb: u32,
    pub lsb: u32,
}

/// Kind of a flow edge (logic between a source and destination slice).
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum FlowKind {
    /// Continuous assignment.
    Assign,
    /// Combinational process (`always_comb`, `always @*`).
    ProcessComb,
    /// Sequential process (flop boundary).
    ProcessSeq,
}

/// Summary edge: bits of `src` flow into bits of `dst` through assign/process `ordinal`.
/// If both slices have equal length the mapping is positional (lsb->lsb); otherwise any
/// overlap with `src` reaches all of `dst`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlowEdge {
    pub src: NetSlice,
    pub dst: NetSlice,
    pub kind: FlowKind,
    pub ordinal: u32,
}

/// Why a connection could not be traced precisely (shown on the pin in the UI).
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum ConnFlagKind {
    ComplexExpr,
    DynamicIndex,
    InterfaceConnection,
}

/// Flag attached to the connection of port `child_port` (by name) of instance `inst`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionFlag {
    pub inst: InstId,
    /// Child port name (works for unresolved children too).
    pub child_port: StrId,
    pub kind: ConnFlagKind,
    /// Source text of the expression.
    pub text: StrId,
    pub loc: Loc,
}

/// Connection of a port (by name) of an instance whose child module is unresolved.
/// Slices live in `ModuleDb::conn_slices[slice_start..slice_start+slice_len]`.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnresolvedConnection {
    pub inst: InstId,
    pub port_name: StrId,
    pub dir_hint: Option<PortDir>,
    pub slice_start: u32,
    pub slice_len: u32,
}

/// Child port tied to a constant (schema v4): the bits of port `port` of `inst` that are not
/// covered by connection slices are driven by a constant, as opposed to left open.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstTie {
    pub inst: InstId,
    /// Child port name.
    pub port: StrId,
    /// Source text of the constant.
    pub text: StrId,
    pub loc: Loc,
}

/// How a textual use touches a net (ADR-0011).
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum RefRole {
    /// The declaration itself; neither drives nor reads. An initializer needs a `Write` too.
    Decl,
    Write,
    Read,
    /// Read as a condition (`if`/`case`/ternary select).
    Control,
    /// Read in a sensitivity list or event control.
    Sensitivity,
    /// Connected to a child input port (the net is read).
    PinIn,
    /// Connected to a child output port (the net is driven).
    PinOut,
    PinInout,
    /// A use that is not understood: counts as used, never reported.
    Opaque,
}

/// The construct a reference appears in. `Assign`/`Process` ordinals are the same as in
/// [`Driver::target`] and [`FlowEdge::ordinal`].
#[derive(
    Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord,
)]
pub enum RefOwner {
    Decl,
    Assign(u32),
    Process(u32),
    /// `initial` / `final` block.
    Initial,
    /// Connection expression of port `port` (child port name) of instance `inst`.
    Pin {
        inst: InstId,
        port: StrId,
    },
    /// Assertions, subroutine bodies, anything else.
    Other,
}

/// Source text range. `end_line`/`end_col` point just past the use (as the frontend reports it).
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SrcSpan {
    pub file: StrId,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

/// One textual use of (a bit range of) a net (schema v4, ADR-0011).
#[derive(Archive, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub net: NetId,
    pub msb: u32,
    pub lsb: u32,
    pub role: RefRole,
    pub owner: RefOwner,
    pub span: SrcSpan,
}

/// One unique module specialization.
#[derive(Archive, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ModuleDb {
    pub meta: Meta,
    pub strings: Vec<String>,
    pub params: Vec<Param>,
    pub types: Vec<TypeDef>,
    pub ports: Vec<Port>,
    pub nets: Vec<Net>,
    pub instances: Vec<Instance>,
    pub connections: Vec<Connection>,
    pub conn_slices: Vec<NetSlice>,
    /// Sorted by `net` (stable w.r.t. insertion order).
    pub drivers: Vec<Driver>,
    /// Sorted by `src.net` (stable w.r.t. insertion order).
    pub flow_edges: Vec<FlowEdge>,
    /// Connections of unresolved children (schema v3).
    pub unresolved_conns: Vec<UnresolvedConnection>,
    /// Flags on connections (schema v3).
    pub connection_flags: Vec<ConnectionFlag>,
    /// Constant tie-offs of child ports (schema v4).
    pub const_ties: Vec<ConstTie>,
    /// Textual uses of nets, in insertion order (schema v4). Indexed by net through
    /// [`crate::ModuleIndex::net_references`].
    pub references: Vec<Reference>,
    /// True once every use and tie-off of this module has been recorded; when false,
    /// connectivity is unknown (schema v4).
    pub references_complete: bool,
}

impl ModuleDb {
    pub fn key(&self) -> ModuleKey {
        self.meta.key
    }

    pub fn interface_hash(&self) -> InterfaceHash {
        self.meta.interface_hash
    }

    pub fn string(&self, id: StrId) -> &str {
        &self.strings[id.idx()]
    }

    pub fn def_name(&self) -> &str {
        self.string(self.meta.def_name)
    }

    /// Slices of a connection.
    pub fn slices(&self, c: &Connection) -> &[NetSlice] {
        let s = c.slice_start as usize;
        &self.conn_slices[s..s + c.slice_len as usize]
    }

    /// Slices of an unresolved connection.
    pub fn unresolved_slices(&self, c: &UnresolvedConnection) -> &[NetSlice] {
        let s = c.slice_start as usize;
        &self.conn_slices[s..s + c.slice_len as usize]
    }

    /// Flags of one instance.
    pub fn flags_of(&self, inst: InstId) -> impl Iterator<Item = &ConnectionFlag> {
        self.connection_flags.iter().filter(move |f| f.inst == inst)
    }

    /// Drivers of one net (binary search over the net-sorted driver table).
    pub fn drivers_of(&self, net: NetId) -> &[Driver] {
        let lo = self.drivers.partition_point(|d| d.net < net);
        let hi = self.drivers.partition_point(|d| d.net <= net);
        &self.drivers[lo..hi]
    }

    /// Flow edges whose source is `net`.
    pub fn flows_from(&self, net: NetId) -> &[FlowEdge] {
        let lo = self.flow_edges.partition_point(|d| d.src.net < net);
        let hi = self.flow_edges.partition_point(|d| d.src.net <= net);
        &self.flow_edges[lo..hi]
    }
}
