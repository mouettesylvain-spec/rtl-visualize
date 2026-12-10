use crate::diag::Diagnostic;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum FrontendError {
    #[error("slang binary not found; tried: {}", .tried.join(", "))]
    SlangNotFound { tried: Vec<String> },
    /// The binary died by a signal answering `--version` (e.g. a mimalloc build on
    /// glibc >= 2.44): it exists, so this is not `SlangNotFound`.
    #[error("slang crashed ({signal}) running --version: {path}")]
    SlangCrashed { path: PathBuf, signal: String },
    #[error("failed to run slang at {path}: {source}")]
    Spawn {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("slang failed with {} diagnostic(s){}", .diagnostics.len(), first_error(.diagnostics))]
    Slang { diagnostics: Vec<Diagnostic> },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid slang AST JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cannot build module database: {0}")]
    Build(String),
    #[error("database error: {0}")]
    Db(String),
}

fn first_error(d: &[Diagnostic]) -> String {
    d.iter()
        .find(|d| d.severity == crate::diag::Severity::Error)
        .map(|d| format!(": {d}"))
        .unwrap_or_default()
}
