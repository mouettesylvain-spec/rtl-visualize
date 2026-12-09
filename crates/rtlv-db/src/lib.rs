//! rtlv-db: per-module columnar database (contract `docs/02-db-schema.md`).
#![deny(unsafe_code)]

mod builder;
mod design;
mod dump;
mod hash;
mod io;
mod model;
mod refs;
mod tb;
mod tb_resolve;
mod topology;
mod trace;

pub use builder::ModuleDbBuilder;
pub use design::{
    Design, DesignError, DesignIndex, HierPath, ModuleIndex, NetConn, PortSummary, Resolved,
    RootEntry, Target, module_file,
};
pub use hash::{InterfaceHash, ModuleKey, hash_source};
pub use io::{DbError, schema_version};
pub use model::*;
pub use refs::{
    Connectivity, ConnectivityReport, DriverSource, InstanceRefs, NetIssue, NetIssueKind, OpenPin,
    SignalNet, SignalRefs,
};
pub use tb::*;
pub use tb_resolve::{
    ComponentTree, NodeStatus, OverrideInfo, Presence, ResolveError, SrcLoc, TEST_TOP, TreeEdge,
    TreeIssue, TreeNode, TreePort, VifBinding, resolve_testbench, uvm_glob_match,
};
pub use topology::{
    DumpComponent, DumpPort, DumpRole, TOPOLOGY_FORMAT, TOPOLOGY_VERSION, TopologyDump,
    TopologyError, overlay, runtime_port_name, tree_from_dump,
};
pub use trace::{EndpointKind, Trace, TraceEndpoint, TraceNet, TraceOptions};

/// On-disk schema version; bump on any layout change.
pub const SCHEMA_VERSION: u32 = 6;
