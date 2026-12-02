//! Incremental, parallel whole-design build with an on-disk cache.
//!
//! The cache directory is the design directory (`index.json` + `<key>.rtlvdb`) plus a
//! sidecar `build-cache.json` mapping a *build id* to the module file produced for it.
//! The build id hashes everything that determines a module's file content: slang and
//! schema versions, definition, parameters, source file path and content hash, the
//! actual `ModuleKey` + `InterfaceHash` of every child, and a caller-supplied salt (the
//! command line / include directories). Because a parent file embeds its children's
//! keys, a child whose key changed forces its direct parents to be rebuilt even when the
//! child's interface hash is unchanged (their own keys, hence grandparents, stay) (see `docs/handoffs/T2c-proposal.md`).

use crate::ast::AstJson;
use crate::build::{ChildInfo, Shared};
use crate::error::FrontendError;
use crate::runner::{SlangConfig, SlangRunner};
use rayon::prelude::*;
use rtlv_db::{DesignIndex, ModuleDb, ModuleKey, SCHEMA_VERSION, module_file};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const SIDECAR: &str = "build-cache.json";

/// Options for [`build_design_incremental_from_ast`].
#[derive(Debug, Clone, Default)]
pub struct IncrOptions {
    /// Delete `*.rtlvdb` files (and stale cache entries) not referenced by this run.
    pub gc: bool,
    /// Worker threads; `None` = rayon default (all cores), `Some(1)` = serial.
    pub threads: Option<usize>,
    /// Extra bytes mixed into every build id (e.g. command-line digest).
    pub salt: Vec<u8>,
}

/// Per unique (definition, params) outcome.
#[derive(Debug, Clone)]
pub struct ModuleTiming {
    pub def_name: String,
    pub params: Vec<(String, String)>,
    pub key: ModuleKey,
    pub reused: bool,
    /// Time to validate the cache entry (reused) or build + write (built).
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
    /// Time spent after slang (discovery excluded from nothing: includes discovery).
    pub total: Duration,
}

#[derive(Serialize, Deserialize, Default)]
struct Sidecar {
    schema_version: u32,
    /// build id (hex) -> module key (hex)
    entries: BTreeMap<String, String>,
}

/// Run slang on `config`, then [`build_design_incremental_from_ast`] with a salt derived
/// from the arguments and include-directory contents.
pub fn build_design_incremental(
    config: &SlangConfig,
    cache_dir: &Path,
    gc: bool,
) -> Result<BuildStats, FrontendError> {
    let runner = SlangRunner::locate()?;
    let ast = runner.run_ast_json(config)?;
    let mut h = blake3::Hasher::new();
    for a in config.argv(Path::new("")) {
        h.update(a.as_encoded_bytes());
        h.update(&[0]);
    }
    for d in &config.incdirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for f in files {
            h.update(f.as_os_str().as_encoded_bytes());
            h.update(&std::fs::read(&f).unwrap_or_default());
        }
    }
    let opts = IncrOptions {
        gc,
        threads: None,
        salt: h.finalize().as_bytes().to_vec(),
    };
    build_design_incremental_from_ast(&ast, cache_dir, &opts)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_tmp(path: &Path) -> PathBuf {
    let mut t = path.as_os_str().to_owned();
    t.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    PathBuf::from(t)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), FrontendError> {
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
    id: String,
    duration: Duration,
}

fn build_id(sh: &Shared<'_>, idx: usize, kids: &HashMap<usize, ChildInfo>, salt: &[u8]) -> String {
    let spec = &sh.disc.modules[idx];
    let (src, _) = sh.source_hash(&spec.source_file);
    let mut h = blake3::Hasher::new();
    let mut s = |x: &str| {
        h.update(&(x.len() as u32).to_le_bytes());
        h.update(x.as_bytes());
    };
    s("rtlv-incr-v1");
    s(&sh.ast.slang_version);
    s(&SCHEMA_VERSION.to_string());
    s(&spec.def_name);
    s(&spec.source_file);
    s(&spec.line.to_string());
    for (n, v) in &spec.params {
        s(n);
        s(v);
    }
    s("kids");
    h.update(&src);
    let mut ks: Vec<_> = kids
        .values()
        .map(|c| (c.key.to_hex(), c.interface_hash.to_hex()))
        .collect();
    ks.sort();
    for (k, i) in ks {
        h.update(k.as_bytes());
        h.update(i.as_bytes());
    }
    h.update(salt);
    h.finalize().to_hex().to_string()
}

fn try_reuse(dir: &Path, key_hex: &str, ast: &AstJson, def_name: &str) -> Option<ChildInfo> {
    let key = ModuleKey::from_hex(key_hex)?;
    let db = ModuleDb::open(module_file(dir, &key)).ok()?;
    if db.key() != key
        || db.def_name() != def_name
        || db.string(db.meta.slang_version) != ast.slang_version
    {
        return None;
    }
    Some(ChildInfo::from_db(&db))
}

/// Incremental build over an already parsed AST. See module docs.
pub fn build_design_incremental_from_ast(
    ast: &AstJson,
    cache_dir: &Path,
    opts: &IncrOptions,
) -> Result<BuildStats, FrontendError> {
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
) -> Result<BuildStats, FrontendError> {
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

    let sidecar: Sidecar = std::fs::read_to_string(dir.join(SIDECAR))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|s: &Sidecar| s.schema_version == SCHEMA_VERSION)
        .unwrap_or_default();

    let mut done: Vec<Option<Done>> = (0..n).map(|_| None).collect();
    for lv in &by_level {
        let results: Vec<(usize, Result<Done, FrontendError>)> = lv
            .par_iter()
            .map(|&idx| {
                let t = Instant::now();
                let spec = &sh.disc.modules[idx];
                let kinfo: HashMap<usize, ChildInfo> = kids[idx]
                    .iter()
                    .filter_map(|&k| Some((k, done[k].as_ref()?.info.clone())))
                    .collect();
                let id = build_id(&sh, idx, &kinfo, &opts.salt);
                if let Some(info) = sidecar
                    .entries
                    .get(&id)
                    .and_then(|k| try_reuse(dir, k, ast, &spec.def_name))
                {
                    return (
                        idx,
                        Ok(Done {
                            info,
                            reused: true,
                            id,
                            duration: t.elapsed(),
                        }),
                    );
                }
                let r = (|| {
                    let b = sh.make_module(idx, &kinfo)?;
                    let bytes =
                        b.db.to_bytes()
                            .map_err(|e| FrontendError::Db(e.to_string()))?;
                    write_atomic(&module_file(dir, &b.db.key()), &bytes)?;
                    Ok(Done {
                        info: ChildInfo {
                            key: b.db.key(),
                            interface_hash: b.db.interface_hash(),
                            ports: b.ports,
                        },
                        reused: false,
                        id,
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
    let rr: Vec<(&str, ModuleKey)> = roots.iter().map(|(n, k)| (n.as_str(), *k)).collect();
    let index_path = dir.join("index.json");
    let tmp = unique_tmp(&index_path);
    DesignIndex::new(&ast.slang_version, &rr)
        .write_to(&tmp)
        .map_err(|e| FrontendError::Db(e.to_string()))?;
    std::fs::rename(&tmp, &index_path)?;

    // Sidecar + gc.
    let live: HashSet<String> = done.iter().map(|d| d.info.key.to_hex()).collect();
    let mut entries = if opts.gc {
        BTreeMap::new()
    } else {
        sidecar.entries
    };
    for d in &done {
        entries.insert(d.id.clone(), d.info.key.to_hex());
    }
    let mut gc_removed = 0;
    if opts.gc {
        for e in std::fs::read_dir(dir)?.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "rtlvdb")
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| !live.contains(s))
                && std::fs::remove_file(&p).is_ok()
            {
                gc_removed += 1;
            }
        }
    }
    let text = serde_json::to_string_pretty(&Sidecar {
        schema_version: SCHEMA_VERSION,
        entries,
    })?;
    write_atomic(&dir.join(SIDECAR), text.as_bytes())?;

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
    let reused = timings.iter().filter(|t| t.reused).count();
    Ok(BuildStats {
        built: timings.len() - reused,
        reused,
        timings,
        roots,
        index_path,
        gc_removed,
        total: t0.elapsed(),
    })
}
