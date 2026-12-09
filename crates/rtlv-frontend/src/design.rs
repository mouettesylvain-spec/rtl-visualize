//! Whole-design build: slang run -> bottom-up `ModuleDb` files + `index.json`.

use crate::ast::AstJson;
use crate::build::{Frontend, ModuleReport};
use crate::discover::ModuleSpec;
use crate::error::FrontendError;
use crate::incremental::{content_hash, write_atomic};
use crate::live::SlangInfo;
use crate::proc::CancelToken;
use crate::runner::SlangConfig;
use crate::toolchain::Toolchain;
use crate::uvm::extract_testbench;
use rtlv_db::{DesignIndex, ModuleDb, ModuleKey, TESTBENCH_FILE, module_file};
use std::path::{Path, PathBuf};

/// Build one module (and, transitively, its children for `ChildRef` resolution) from a
/// parsed AST. `spec` must be one of the modules found by `discover_ast`.
pub fn build_module(ast: &AstJson, spec: &ModuleSpec) -> Result<ModuleDb, FrontendError> {
    build_module_with_report(ast, spec).map(|x| x.0)
}

/// Like [`build_module`], also returning the lossy-handling report.
pub fn build_module_with_report(
    ast: &AstJson,
    spec: &ModuleSpec,
) -> Result<(ModuleDb, ModuleReport), FrontendError> {
    let mut fe = Frontend::new(ast);
    let idx = fe.spec_index_of(spec).ok_or_else(|| {
        FrontendError::Build(format!(
            "module `{}` with params {:?} not found in the elaborated design",
            spec.def_name, spec.params
        ))
    })?;
    fe.build(idx)?;
    let rep = fe.report(idx).cloned().unwrap_or_default();
    let db = fe
        .take_db(idx)
        .ok_or_else(|| FrontendError::Build("module was not built".into()))?;
    Ok((db, rep))
}

/// Result of [`build_design`].
#[derive(Debug, Clone)]
pub struct DesignBuild {
    pub index_path: PathBuf,
    pub modules: Vec<BuiltModule>,
    /// (root instance name, key)
    pub roots: Vec<(String, ModuleKey)>,
    /// The slang binary that ran, with a notice if the helper was found but not used or
    /// failed. `None` for builds from an already parsed AST.
    pub slang: Option<SlangInfo>,
    /// `testbench.rtlvdb`, when the design has a UVM testbench (ADR-0013).
    pub testbench: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct BuiltModule {
    pub key: ModuleKey,
    pub file: PathBuf,
    pub report: ModuleReport,
}

/// Run slang on `config`, build every unique module and write `index.json` + `<key>.rtlvdb`.
pub fn build_design(config: &SlangConfig, out_dir: &Path) -> Result<DesignBuild, FrontendError> {
    let config = config.with_uvm();
    let (ast, slang) = Toolchain::from_env(&CancelToken::new())?.run_ast_json(&config)?;
    let mut built = build_design_from_ast(&ast, out_dir)?;
    built.slang = Some(slang);
    Ok(built)
}

/// [`build_design`] over an already parsed AST.
pub fn build_design_from_ast(ast: &AstJson, out_dir: &Path) -> Result<DesignBuild, FrontendError> {
    std::fs::create_dir_all(out_dir)?;
    let mut fe = Frontend::new(ast);
    fe.build_all()?;
    let mut modules = Vec::new();
    let mut keys = Vec::new();
    for i in 0..fe.discovery().modules.len() {
        let db = fe.db(i).expect("built");
        let key = db.key();
        let file = module_file(out_dir, &key);
        db.write_to(&file)
            .map_err(|e| FrontendError::Db(e.to_string()))?;
        modules.push(BuiltModule {
            key,
            file,
            report: fe.report(i).cloned().unwrap_or_default(),
        });
        keys.push(key);
    }
    let roots: Vec<(String, ModuleKey)> =
        fe.roots().into_iter().map(|(n, i)| (n, keys[i])).collect();
    let rr: Vec<(&str, ModuleKey)> = roots.iter().map(|(n, k)| (n.as_str(), *k)).collect();
    let index_path = out_dir.join("index.json");
    let testbench = write_testbench(ast, out_dir)?.map(|_| out_dir.join(TESTBENCH_FILE));
    let mut index = DesignIndex::new(&ast.slang_version, &rr);
    if testbench.is_some() {
        index = index.with_testbench();
    }
    index
        .write_to(&index_path)
        .map_err(|e| FrontendError::Db(e.to_string()))?;
    Ok(DesignBuild {
        index_path,
        modules,
        roots,
        slang: None,
        testbench,
    })
}

/// The testbench database of `ast` (ADR-0013); never fails the build: an extraction
/// that panics yields none.
pub(crate) fn testbench_bytes(ast: &AstJson) -> Result<Option<Vec<u8>>, FrontendError> {
    let tb = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| extract_testbench(ast)))
        .ok()
        .flatten();
    tb.map(|t| t.to_bytes().map_err(|e| FrontendError::Db(e.to_string())))
        .transpose()
}

/// Write (or remove a stale) `testbench.rtlvdb` in `dir`; returns the content hash.
pub(crate) fn write_testbench(ast: &AstJson, dir: &Path) -> Result<Option<String>, FrontendError> {
    let path = dir.join(TESTBENCH_FILE);
    match testbench_bytes(ast)? {
        Some(bytes) => {
            if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
                write_atomic(&path, &bytes)?;
            }
            Ok(Some(content_hash(&bytes)))
        }
        None => {
            let _ = std::fs::remove_file(&path);
            Ok(None)
        }
    }
}
