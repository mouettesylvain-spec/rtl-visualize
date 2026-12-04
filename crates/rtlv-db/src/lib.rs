//! rtlv-db: per-module columnar database (contract `docs/02-db-schema.md`).
#![deny(unsafe_code)]

mod builder;
mod design;
mod dump;
mod hash;
mod io;
mod model;
mod refs;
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
pub use trace::{EndpointKind, Trace, TraceEndpoint, TraceNet, TraceOptions};

/// On-disk schema version; bump on any layout change.
pub const SCHEMA_VERSION: u32 = 4;
