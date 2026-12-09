//! Slang frontend: runs slang, parses its AST JSON and discovers the unique
//! (definition, parameter set) pairs actually used below a top module.

mod ast;
mod build;
mod canon;
mod design;
mod diag;
mod discover;
mod error;
mod facts;
mod guard;
mod incremental;
mod inputs;
mod live;
mod proc;
mod refs;
mod runner;
mod sanitize;
mod source;
mod toolchain;
mod types;
mod utf8;
mod uvm;
mod watch;

pub use ast::{AstJson, Body, Member, Val, Via};
pub use build::{Frontend, ModuleReport, ReportItem, ReportKind};
pub use design::{
    BuiltModule, DesignBuild, build_design, build_design_from_ast, build_module,
    build_module_with_report,
};
pub use diag::{Diagnostic, Severity, parse_diagnostics};
pub use discover::{Discovery, Edge, ModuleSpec, discover, discover_ast};
pub use error::FrontendError;
pub use incremental::{
    BuildStats, IncrOptions, ModuleTiming, SlangUse, build_design_incremental,
    build_design_incremental_from_ast, build_design_incremental_reported,
};
pub use live::{
    BuildFailure, FailureKind, LiveBuild, LiveBuilder, LiveModule, LiveOpenError, LiveOptions,
    Quality, SlangInfo,
};
pub use proc::CancelToken;
pub use runner::{
    DEFAULT_SLANG_PATH, SlangConfig, SlangRunner, resolve_slang, resolve_slang_from_env,
};
pub use uvm::extract_testbench;
pub use watch::{WatchSet, module_names, module_names_in_file};
