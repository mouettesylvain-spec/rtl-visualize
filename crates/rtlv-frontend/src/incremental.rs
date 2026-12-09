//! Incremental, parallel whole-design build with an on-disk cache.
//!
//! The cache directory is the design directory (`index.json` + `<key>.rtlvdb`) plus the
//! manifest `slang-inputs.json`.
//!
//! * If nothing slang read has changed since the manifest was written (see `inputs.rs`)
//!   and the module files are intact, slang is not run at all.
//! * Otherwise every module is rebuilt in memory from the new AST (cheap next to slang)
//!   and only files whose bytes differ are written ("built"). A module's content may
//!   depend on packages and headers, which its `ModuleKey` does not cover, so such a
//!   file can change under an unchanged key. A child whose key changed also changes its
//!   direct parents' bytes (see `docs/handoffs/T2c-proposal.md`).

use crate::ast::AstJson;
use crate::build::{ChildInfo, Shared};
use crate::design::write_testbench;
use crate::error::FrontendError;
use crate::inputs::{Inputs, Plan, Request};
use crate::live::SlangInfo;
use crate::proc::CancelToken;
use crate::runner::SlangConfig;
use crate::toolchain::Toolchain;
use rayon::prelude::*;
use rtlv_db::{DesignIndex, ModuleKey, SCHEMA_VERSION, TESTBENCH_FILE, module_file};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MANIFEST: &str = "slang-inputs.json";
/// Sidecar of earlier versions, no longer used.
const OLD_SIDECAR: &str = "build-cache.json";

/// Options for [`build_design_incremental_from_ast`].
#[derive(Debug, Clone, Default)]
pub struct IncrOptions {
    /// Delete `*.rtlvdb` files not referenced by this run.
    pub gc: bool,
    /// Worker threads; `None` = rayon default (all cores), `Some(1)` = serial.
    pub threads: Option<usize>,
    /// Unused since reuse is decided by comparing file contents; kept for compatibility.
    pub salt: Vec<u8>,
}

/// Per unique (definition, params) outcome.
#[derive(Debug, Clone)]
pub struct ModuleTiming {
    pub def_name: String,
    pub params: Vec<(String, String)>,
    pub key: ModuleKey,
    /// The file on disk already had the right content (nothing written).
    pub reused: bool,
    /// Time to check (slang skipped) or build, compare and possibly write the module.
    pub duration: Duration,
}

#[derive(Debug, Clone)]
pub struct BuildStats {
    pub built: usize,
    pub reused: usize,
    /// In discovery order (same order as `Discovery::modules`).
    pub timings: Vec<ModuleTiming>,
    pub roots: Vec<(String, ModuleKey)>,
    pub index_path: PathBuf,
    /// Files removed by gc.
    pub gc_removed: usize,
    /// Time of the module stage; a slang run is not included.
    pub total: Duration,
    /// The slang binary that produced the result, with a notice if the helper was found
    /// but not used or failed. `None` for builds from an already parsed AST.
    pub slang: Option<SlangInfo>,
    /// `testbench.rtlvdb`, when the design has a UVM testbench (ADR-0013).
    pub testbench: Option<PathBuf>,
}

/// What [`build_design_incremental_reported`] did about slang.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlangUse {
    /// No input changed: the result came from the cache.
    Skipped,
    Ran {
        /// Why the cache could not answer.
        reason: String,
        /// Why the next run will have to run slang again, if it will.
        not_cached: Option<String>,
    },
}

/// Fingerprint of this crate's sources: a manifest written by a different frontend
/// must not skip slang, since its module files may be outdated.
pub(crate) fn frontend_tag() -> String {
    let mut h = blake3::Hasher::new();
    for src in [
        include_str!("ast.rs"),
        include_str!("build.rs"),
        include_str!("canon.rs"),
        include_str!("discover.rs"),
        include_str!("facts.rs"),
        include_str!("refs.rs"),
        include_str!("source.rs"),
        include_str!("incremental.rs"),
        include_str!("inputs.rs"),
        include_str!("live.rs"),
        include_str!("proc.rs"),
        include_str!("sanitize.rs"),
        include_str!("toolchain.rs"),
        include_str!("watch.rs"),
        include_str!("runner.rs"),
        include_str!("types.rs"),
        include_str!("uvm.rs"),
    ] {
        h.update(src.as_bytes());
        h.update(&[0]);
    }
    h.finalize().to_hex().to_string()
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    tag: String,
    schema_version: u32,
    inputs: Inputs,
    modules: Vec<CachedModule>,
    /// (root instance name, key hex)
    roots: Vec<(String, String)>,
    /// What ran, when it was not the binary the manifest is keyed by.
    #[serde(default)]
    fallback: Option<SlangInfo>,
    /// Content hash of `testbench.rtlvdb`, if there is one.
    #[serde(default)]
    testbench: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedModule {
    def_name: String,
    params: Vec<(String, String)>,
    key: String,
    file_hash: String,
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    serde_json::from_str(&text)
        .ok()
        .filter(|m: &Manifest| m.tag == frontend_tag() && m.schema_version == SCHEMA_VERSION)
}

/// Run slang on `config` (unless nothing it reads has changed since the last run into
/// `cache_dir`) and bring the cache up to date.
pub fn build_design_incremental(
    config: &SlangConfig,
    cache_dir: &Path,
    gc: bool,
) -> Result<BuildStats, FrontendError> {
    build_design_incremental_reported(config, cache_dir, gc).map(|r| r.0)
}

/// [`build_design_incremental`], also telling whether slang ran and why. Slang warnings
/// are not replayed when it is skipped.
pub fn build_design_incremental_reported(
    config: &SlangConfig,
    cache_dir: &Path,
    gc: bool,
) -> Result<(BuildStats, SlangUse), FrontendError> {
    let t0 = Instant::now();
    let config = &config.with_uvm();
    let tools = Toolchain::from_env(&CancelToken::new())?;
    std::fs::create_dir_all(cache_dir)?;
    let request = Request::new(&tools.primary, config);
    let manifest = read_manifest(cache_dir);
    let reason = match (&request, &manifest) {
        (Err(e), _) => e.clone(),
        (Ok(_), None) => "no usable manifest".into(),
        (Ok(r), Some(m)) => match m
            .inputs
            .verify(r)
            .and_then(|()| check_testbench(cache_dir, m))
            .and_then(|()| check_modules(cache_dir, m))
        {
            Ok(timings) => {
                let mut stats = from_manifest(cache_dir, m, timings, gc, t0)?;
                stats.slang = Some(m.fallback.clone().unwrap_or_else(|| tools.info()));
                return Ok((stats, SlangUse::Skipped));
            }
            Err(e) => e,
        },
    };
    let plan = request.and_then(|r| Plan::new(r, manifest.as_ref().map(|m| &m.inputs)));
    // never leave a manifest behind that does not describe this run
    let _ = std::fs::remove_file(cache_dir.join(MANIFEST));

    let tmp = tempfile::Builder::new().prefix("rtlv-deps-").tempdir()?;
    let mall = tmp.path().join("all.d");
    let mut cfg = config.clone();
    if plan.is_ok() {
        cfg.extra_args.push("--Mall".into());
        let p = mall
            .to_str()
            .ok_or_else(|| FrontendError::Build("non UTF-8 temporary directory".into()))?;
        cfg.extra_args.push(p.into());
    }
    let (ast, slang) = tools.run_ast_json(&cfg)?;
    let opts = IncrOptions {
        gc,
        ..Default::default()
    };
    let (mut stats, hashes, tb_hash) = build_from_ast(&ast, cache_dir, &opts)?;
    let fallback = (slang.path != tools.primary.path).then(|| slang.clone());
    stats.slang = Some(slang);

    let inputs = plan.and_then(|p| {
        let list = std::fs::read_to_string(&mall).map_err(|e| format!("dependency list: {e}"))?;
        let inputs = p.finish(&list)?;
        match &fallback {
            Some(f) => inputs.also_ran(&f.path),
            None => Ok(inputs),
        }
    });
    let not_cached = match inputs {
        Ok(inputs) => {
            write_manifest(cache_dir, inputs, &stats, &hashes, fallback, tb_hash)?;
            None
        }
        Err(e) => Some(e),
    };
    Ok((stats, SlangUse::Ran { reason, not_cached }))
}

fn write_manifest(
    dir: &Path,
    inputs: Inputs,
    stats: &BuildStats,
    hashes: &[String],
    fallback: Option<SlangInfo>,
    testbench: Option<String>,
) -> Result<(), FrontendError> {
    let m = Manifest {
        fallback,
        testbench,
        tag: frontend_tag(),
        schema_version: SCHEMA_VERSION,
        inputs,
        modules: stats
            .timings
            .iter()
            .zip(hashes)
            .map(|(t, h)| CachedModule {
                def_name: t.def_name.clone(),
                params: t.params.clone(),
                key: t.key.to_hex(),
                file_hash: h.clone(),
            })
            .collect(),
        roots: stats
            .roots
            .iter()
            .map(|(n, k)| (n.clone(), k.to_hex()))
            .collect(),
    };
    write_atomic(&dir.join(MANIFEST), serde_json::to_string(&m)?.as_bytes())
}

pub(crate) fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn parse_key(s: &str) -> Result<ModuleKey, String> {
    ModuleKey::from_hex(s).ok_or_else(|| "damaged manifest".into())
}

/// The testbench file is as recorded (absent if there was none).
fn check_testbench(dir: &Path, m: &Manifest) -> Result<(), String> {
    let now = std::fs::read(dir.join(TESTBENCH_FILE))
        .ok()
        .map(|b| content_hash(&b));
    if now == m.testbench {
        Ok(())
    } else {
        Err("cached testbench missing or altered".into())
    }
}

/// Every module file of the manifest is present with the recorded content.
fn check_modules(dir: &Path, m: &Manifest) -> Result<Vec<ModuleTiming>, String> {
    m.modules
        .par_iter()
        .map(|c| {
            let t = Instant::now();
            let key = parse_key(&c.key)?;
            let ok = std::fs::read(module_file(dir, &key))
                .is_ok_and(|b| content_hash(&b) == c.file_hash);
            if !ok {
                return Err(format!("cached module `{}` missing or altered", c.def_name));
            }
            Ok(ModuleTiming {
                def_name: c.def_name.clone(),
                params: c.params.clone(),
                key,
                reused: true,
                duration: t.elapsed(),
            })
        })
        .collect()
}

fn from_manifest(
    dir: &Path,
    m: &Manifest,
    timings: Vec<ModuleTiming>,
    gc: bool,
    t0: Instant,
) -> Result<BuildStats, FrontendError> {
    let roots = m
        .roots
        .iter()
        .map(|(n, k)| Ok((n.clone(), parse_key(k).map_err(FrontendError::Build)?)))
        .collect::<Result<Vec<_>, FrontendError>>()?;
    let testbench = m.testbench.is_some().then(|| dir.join(TESTBENCH_FILE));
    let index_path = write_index(
        dir,
        &m.inputs.request.slang_version,
        &roots,
        testbench.is_some(),
    )?;
    let gc_removed = if gc {
        collect_garbage(dir, &timings)?
    } else {
        0
    };
    Ok(BuildStats {
        built: 0,
        reused: timings.len(),
        timings,
        roots,
        index_path,
        gc_removed,
        total: t0.elapsed(),
        slang: None,
        testbench,
    })
}

fn write_index(
    dir: &Path,
    slang_version: &str,
    roots: &[(String, ModuleKey)],
    testbench: bool,
) -> Result<PathBuf, FrontendError> {
    let rr: Vec<(&str, ModuleKey)> = roots.iter().map(|(n, k)| (n.as_str(), *k)).collect();
    let path = dir.join("index.json");
    let tmp = unique_tmp(&path);
    let mut index = DesignIndex::new(slang_version, &rr);
    if testbench {
        index = index.with_testbench();
    }
    index
        .write_to(&tmp)
        .map_err(|e| FrontendError::Db(e.to_string()))?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Delete module files not used by `live`; returns how many.
fn collect_garbage(dir: &Path, live: &[ModuleTiming]) -> Result<usize, FrontendError> {
    let live: HashSet<String> = live.iter().map(|t| t.key.to_hex()).collect();
    let mut removed = 0;
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "rtlvdb")
            && p.file_name().is_none_or(|n| n != TESTBENCH_FILE)
            && p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| !live.contains(s))
            && std::fs::remove_file(&p).is_ok()
        {
            removed += 1;
        }
    }
    Ok(removed)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn unique_tmp(path: &Path) -> PathBuf {
    let mut t = path.as_os_str().to_owned();
    t.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    PathBuf::from(t)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FrontendError> {
    let tmp = unique_tmp(path);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

struct Done {
    info: ChildInfo,
    reused: bool,
    file_hash: String,
    duration: Duration,
}

/// Incremental build over an already parsed AST. See module docs.
pub fn build_design_incremental_from_ast(
    ast: &AstJson,
    cache_dir: &Path,
    opts: &IncrOptions,
) -> Result<BuildStats, FrontendError> {
    build_from_ast(ast, cache_dir, opts).map(|r| r.0)
}

/// Built: the stats, the content hash of each module file in `timings` order, and that of
/// the testbench file.
type Outcome = (BuildStats, Vec<String>, Option<String>);

/// Also returns the content hash of each module file, in `timings` order.
fn build_from_ast(
    ast: &AstJson,
    cache_dir: &Path,
    opts: &IncrOptions,
) -> Result<Outcome, FrontendError> {
    let t0 = Instant::now();
    std::fs::create_dir_all(cache_dir)?;
    match opts.threads {
        Some(n) => {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(n.max(1))
                .build()
                .map_err(|e| FrontendError::Build(e.to_string()))?;
            pool.install(|| run(ast, cache_dir, opts, t0))
        }
        None => run(ast, cache_dir, opts, t0),
    }
}

fn run(
    ast: &AstJson,
    dir: &Path,
    opts: &IncrOptions,
    t0: Instant,
) -> Result<Outcome, FrontendError> {
    let sh = Shared::new(ast);
    let n = sh.disc.modules.len();
    let kids: Vec<Vec<usize>> = (0..n).map(|i| sh.kids(i)).collect();

    // Dependency levels (0 = leaves); a cycle is an error.
    let mut level = vec![usize::MAX; n];
    let mut state = vec![0u8; n];
    fn lvl(i: usize, kids: &[Vec<usize>], level: &mut [usize], state: &mut [u8]) -> Option<usize> {
        match state[i] {
            2 => return Some(level[i]),
            1 => return None,
            _ => {}
        }
        state[i] = 1;
        let mut l = 0;
        for &k in &kids[i] {
            l = l.max(lvl(k, kids, level, state)? + 1);
        }
        state[i] = 2;
        level[i] = l;
        Some(l)
    }
    for i in 0..n {
        if lvl(i, &kids, &mut level, &mut state).is_none() {
            return Err(FrontendError::Build(format!(
                "recursive instantiation of `{}`",
                sh.disc.modules[i].def_name
            )));
        }
    }
    let max_level = level.iter().copied().max().unwrap_or(0);
    let mut by_level: Vec<Vec<usize>> = vec![Vec::new(); max_level + 1];
    for (i, &l) in level.iter().enumerate() {
        by_level[l].push(i);
    }

    let mut done: Vec<Option<Done>> = (0..n).map(|_| None).collect();
    for lv in &by_level {
        let results: Vec<(usize, Result<Done, FrontendError>)> = lv
            .par_iter()
            .map(|&idx| {
                let t = Instant::now();
                let kinfo: HashMap<usize, ChildInfo> = kids[idx]
                    .iter()
                    .filter_map(|&k| Some((k, done[k].as_ref()?.info.clone())))
                    .collect();
                let r = (|| {
                    let b = sh.make_module(idx, &kinfo)?;
                    let bytes =
                        b.db.to_bytes()
                            .map_err(|e| FrontendError::Db(e.to_string()))?;
                    let path = module_file(dir, &b.db.key());
                    let reused = std::fs::read(&path).is_ok_and(|old| old == bytes);
                    if !reused {
                        write_atomic(&path, &bytes)?;
                    }
                    Ok(Done {
                        info: ChildInfo {
                            key: b.db.key(),
                            interface_hash: b.db.interface_hash(),
                            ports: b.ports,
                        },
                        reused,
                        file_hash: content_hash(&bytes),
                        duration: t.elapsed(),
                    })
                })();
                (idx, r)
            })
            .collect();
        for (idx, r) in results {
            done[idx] = Some(r?);
        }
    }
    let done: Vec<Done> = done.into_iter().map(|d| d.expect("all built")).collect();

    let roots: Vec<(String, ModuleKey)> = sh
        .roots()
        .into_iter()
        .map(|(name, i)| (name, done[i].info.key))
        .collect();
    let tb_hash = write_testbench(ast, dir)?;
    let testbench = tb_hash.as_ref().map(|_| dir.join(TESTBENCH_FILE));
    let index_path = write_index(dir, &ast.slang_version, &roots, testbench.is_some())?;
    let _ = std::fs::remove_file(dir.join(OLD_SIDECAR));

    let timings: Vec<ModuleTiming> = done
        .iter()
        .enumerate()
        .map(|(i, d)| ModuleTiming {
            def_name: sh.disc.modules[i].def_name.clone(),
            params: sh.disc.modules[i].params.clone(),
            key: d.info.key,
            reused: d.reused,
            duration: d.duration,
        })
        .collect();
    let gc_removed = if opts.gc {
        collect_garbage(dir, &timings)?
    } else {
        0
    };
    let hashes = done.into_iter().map(|d| d.file_hash).collect();
    let reused = timings.iter().filter(|t| t.reused).count();
    let stats = BuildStats {
        built: timings.len() - reused,
        reused,
        timings,
        roots,
        index_path,
        gc_removed,
        total: t0.elapsed(),
        slang: None,
        testbench,
    };
    Ok((stats, hashes, tb_hash))
}
