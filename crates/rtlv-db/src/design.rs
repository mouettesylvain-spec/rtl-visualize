//! `Design`: index.json + lazy per-module loader, instance-path resolution and
//! lazily built, memory-only inverse indices.
//!
//! Directory layout: `<dir>/index.json` and `<dir>/<module key hex>.rtlvdb`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::SCHEMA_VERSION;
use crate::hash::ModuleKey;
use crate::io::DbError;
use crate::model::*;

#[derive(Debug, thiserror::Error)]
pub enum DesignError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid index.json: {0}")]
    Index(String),
    #[error("no such root: {0}")]
    NoSuchRoot(String),
    #[error("instance path `{path}` not found at `{rest}`")]
    PathNotFound { path: String, rest: String },
    #[error("inconsistent module database: {0}")]
    Corrupt(String),
}

/// One root (top-level) module of a design.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootEntry {
    /// Instance-path name of the root (usually the module's definition name).
    pub name: String,
    /// Hex `ModuleKey`.
    pub key: String,
}

/// Contents of `index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignIndex {
    pub schema_version: u32,
    pub slang_version: String,
    pub roots: Vec<RootEntry>,
    /// Testbench database file next to `index.json` (schema v5), absent without UVM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub testbench: Option<String>,
}

impl DesignIndex {
    pub fn new(slang_version: &str, roots: &[(&str, ModuleKey)]) -> Self {
        DesignIndex {
            schema_version: SCHEMA_VERSION,
            slang_version: slang_version.to_owned(),
            roots: roots
                .iter()
                .map(|(n, k)| RootEntry {
                    name: (*n).to_owned(),
                    key: k.to_hex(),
                })
                .collect(),
            testbench: None,
        }
    }

    /// List `testbench.rtlvdb` in the index.
    pub fn with_testbench(mut self) -> Self {
        self.testbench = Some(crate::tb::TESTBENCH_FILE.to_owned());
        self
    }

    /// Write atomically (tmp + rename).
    pub fn write_to(&self, path: impl AsRef<Path>) -> Result<(), DesignError> {
        let path = path.as_ref();
        let text =
            serde_json::to_string_pretty(self).map_err(|e| DesignError::Index(e.to_string()))?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn read(path: impl AsRef<Path>) -> Result<Self, DesignError> {
        let text = std::fs::read_to_string(path)?;
        let idx: DesignIndex =
            serde_json::from_str(&text).map_err(|e| DesignError::Index(e.to_string()))?;
        if idx.schema_version != SCHEMA_VERSION {
            return Err(DbError::SchemaMismatch {
                found: idx.schema_version,
                expected: SCHEMA_VERSION,
            }
            .into());
        }
        Ok(idx)
    }
}

/// Path of file for `key` inside `dir`.
pub fn module_file(dir: &Path, key: &ModuleKey) -> PathBuf {
    dir.join(format!("{}.rtlvdb", key.to_hex()))
}

/// Connection entry on a net (inverse index): which connection/slice touches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetConn {
    /// Index into `ModuleDb::connections`.
    pub conn: u32,
    /// Index into `ModuleDb::conn_slices`.
    pub slice: u32,
    /// Child-port bit that the slice's lsb maps to (slices are MSB-first, so this is the
    /// total width of the slices after it in the connection).
    pub offset: u32,
}

/// Memoized per-port summary: the internal net a port is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortSummary {
    pub net: NetId,
    pub width: u32,
    pub dir: PortDir,
}

struct Csr<T> {
    off: Vec<u32>,
    ent: Vec<T>,
}

impl<T: Copy> Csr<T> {
    fn build(n: usize, items: impl Iterator<Item = (usize, T)>) -> Csr<T> {
        let items: Vec<(usize, T)> = items.collect();
        let mut off = vec![0u32; n + 1];
        for (k, _) in &items {
            off[k + 1] += 1;
        }
        for i in 0..n {
            off[i + 1] += off[i];
        }
        let mut fill = off.clone();
        let mut ent: Vec<Option<T>> = vec![None; items.len()];
        for (k, v) in items {
            ent[fill[k] as usize] = Some(v);
            fill[k] += 1;
        }
        Csr {
            off,
            ent: ent.into_iter().map(|e| e.unwrap()).collect(),
        }
    }
    fn get(&self, k: usize) -> &[T] {
        &self.ent[self.off[k] as usize..self.off[k + 1] as usize]
    }
}

/// Inverse indices of one module (memory only, built on first use).
pub struct ModuleIndex {
    net_conns: Csr<NetConn>,
    net_uconns: Csr<NetConn>,
    net_ports: Csr<PortId>,
    net_refs: Csr<u32>,
    inst_conns: Csr<u32>,
    inst_iface_members: Csr<NetId>,
    port_summary: Vec<PortSummary>,
}

impl ModuleIndex {
    pub(crate) fn build(db: &ModuleDb) -> ModuleIndex {
        let mut net_items = Vec::with_capacity(db.conn_slices.len());
        let mut inst_items = Vec::with_capacity(db.connections.len());
        for (ci, c) in db.connections.iter().enumerate() {
            inst_items.push((c.inst.idx(), ci as u32));
            let mut offset = 0u32;
            let start = c.slice_start as usize;
            for si in (start..start + c.slice_len as usize).rev() {
                let s = db.conn_slices[si];
                net_items.push((
                    s.net.idx(),
                    NetConn {
                        conn: ci as u32,
                        slice: si as u32,
                        offset,
                    },
                ));
                offset += s.msb.abs_diff(s.lsb) + 1;
            }
        }
        let mut uitems = Vec::new();
        for (ci, c) in db.unresolved_conns.iter().enumerate() {
            let mut offset = 0u32;
            let start = c.slice_start as usize;
            for si in (start..start + c.slice_len as usize).rev() {
                let s = db.conn_slices[si];
                uitems.push((
                    s.net.idx(),
                    NetConn {
                        conn: ci as u32,
                        slice: si as u32,
                        offset,
                    },
                ));
                offset += s.msb.abs_diff(s.lsb) + 1;
            }
        }
        let port_items = db
            .ports
            .iter()
            .enumerate()
            .map(|(i, p)| (p.net.idx(), PortId(i as u32)));
        ModuleIndex {
            net_conns: Csr::build(db.nets.len(), net_items.into_iter()),
            net_uconns: Csr::build(db.nets.len(), uitems.into_iter()),
            net_ports: Csr::build(db.nets.len(), port_items),
            net_refs: Csr::build(
                db.nets.len(),
                db.references
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (r.net.idx(), i as u32)),
            ),
            inst_conns: Csr::build(db.instances.len(), inst_items.into_iter()),
            inst_iface_members: Csr::build(
                db.instances.len(),
                db.nets
                    .iter()
                    .enumerate()
                    .filter_map(|(i, n)| match n.kind {
                        NetKind::IfaceMember { inst, .. } if inst.idx() < db.instances.len() => {
                            Some((inst.idx(), NetId(i as u32)))
                        }
                        _ => None,
                    }),
            ),
            port_summary: db
                .ports
                .iter()
                .map(|p| PortSummary {
                    net: p.net,
                    width: db.nets[p.net.idx()].width,
                    dir: p.dir,
                })
                .collect(),
        }
    }

    /// Connections (slices) touching `net`.
    pub fn net_connections(&self, net: NetId) -> &[NetConn] {
        self.net_conns.get(net.idx())
    }
    /// Unresolved-child connections (index into `ModuleDb::unresolved_conns`) touching `net`.
    pub fn net_unresolved_connections(&self, net: NetId) -> &[NetConn] {
        self.net_uconns.get(net.idx())
    }
    /// Ports bound to `net`.
    pub fn net_ports(&self, net: NetId) -> &[PortId] {
        self.net_ports.get(net.idx())
    }
    /// Indices into `ModuleDb::references` of the uses of `net`, in insertion order.
    pub fn net_references(&self, net: NetId) -> &[u32] {
        self.net_refs.get(net.idx())
    }
    /// Indices into `ModuleDb::connections` of the connections of `inst`.
    pub fn inst_connections(&self, inst: InstId) -> &[u32] {
        self.inst_conns.get(inst.idx())
    }
    /// [`NetKind::IfaceMember`] nets that use members of interface instance `inst`.
    pub fn inst_iface_members(&self, inst: InstId) -> &[NetId] {
        self.inst_iface_members.get(inst.idx())
    }
    /// Memoized `port -> internal net` summary.
    pub fn port_summary(&self, port: PortId) -> PortSummary {
        self.port_summary[port.idx()]
    }
}

pub(crate) struct Entry {
    pub db: Arc<ModuleDb>,
    index: OnceLock<Arc<ModuleIndex>>,
}

impl Entry {
    pub(crate) fn index(&self) -> Arc<ModuleIndex> {
        self.index
            .get_or_init(|| Arc::new(ModuleIndex::build(&self.db)))
            .clone()
    }
}

/// Instance path from a root: root module + chain of instance ids.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HierPath {
    pub root: ModuleKey,
    pub insts: Vec<InstId>,
}

/// What a resolved instance path points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Module(ModuleKey),
    Unresolved { def_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub hier: HierPath,
    pub target: Target,
}

/// A design: root keys plus a lazy loader over the module files next to `index.json`.
pub struct Design {
    dir: PathBuf,
    index: DesignIndex,
    roots: Vec<(String, ModuleKey)>,
    cache: Mutex<HashMap<ModuleKey, Arc<Entry>>>,
    loads: AtomicUsize,
}

impl Design {
    /// Open `index.json`. Does not load any module.
    pub fn open(index_path: impl AsRef<Path>) -> Result<Design, DesignError> {
        let index_path = index_path.as_ref();
        let index = DesignIndex::read(index_path)?;
        let dir = index_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut roots = Vec::new();
        for r in &index.roots {
            let k = ModuleKey::from_hex(&r.key)
                .ok_or_else(|| DesignError::Index(format!("bad root key `{}`", r.key)))?;
            roots.push((r.name.clone(), k));
        }
        Ok(Design {
            dir,
            index,
            roots,
            cache: Mutex::new(HashMap::new()),
            loads: AtomicUsize::new(0),
        })
    }

    pub fn index(&self) -> &DesignIndex {
        &self.index
    }

    /// Load the testbench database listed in `index.json`, if any.
    pub fn testbench(&self) -> Result<Option<crate::tb::TbDb>, DesignError> {
        let Some(name) = &self.index.testbench else {
            return Ok(None);
        };
        if name.is_empty() || name.contains(['/', '\\']) || name == ".." {
            return Err(DesignError::Index(format!("bad testbench file `{name}`")));
        }
        Ok(Some(crate::tb::TbDb::open(self.dir.join(name))?))
    }

    pub fn roots(&self) -> &[(String, ModuleKey)] {
        &self.roots
    }

    /// Number of module files read from disk so far (cache misses).
    pub fn load_count(&self) -> usize {
        self.loads.load(Ordering::Relaxed)
    }

    /// Number of modules currently cached.
    pub fn cached_count(&self) -> usize {
        self.cache.lock().unwrap().len()
    }

    pub(crate) fn entry(&self, key: &ModuleKey) -> Result<Arc<Entry>, DesignError> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(e) = cache.get(key) {
            return Ok(e.clone());
        }
        let db = ModuleDb::open(module_file(&self.dir, key))?;
        if db.key() != *key {
            return Err(DesignError::Corrupt(format!(
                "file for {key} contains module {}",
                db.key()
            )));
        }
        self.loads.fetch_add(1, Ordering::Relaxed);
        let e = Arc::new(Entry {
            db: Arc::new(db),
            index: OnceLock::new(),
        });
        cache.insert(*key, e.clone());
        Ok(e)
    }

    /// Load (or fetch from cache) a module.
    pub fn module(&self, key: &ModuleKey) -> Result<Arc<ModuleDb>, DesignError> {
        Ok(self.entry(key)?.db.clone())
    }

    /// Lazily built inverse indices of a module.
    pub fn module_index(&self, key: &ModuleKey) -> Result<Arc<ModuleIndex>, DesignError> {
        Ok(self.entry(key)?.index())
    }

    /// Resolve a dotted instance path such as `top.u_core.u_alu`. The first segment is a
    /// root name. Instances match by `name`, by `gen_path` (which already includes the
    /// instance name, e.g. `g[1].u`) or by `gen_path.name`; on ambiguity `name`/`gen_path`
    /// (longest first) are tried before the legacy `gen_path.name`, with backtracking.
    pub fn resolve(&self, path: &str) -> Result<Resolved, DesignError> {
        let (root_name, root_key) = self
            .roots
            .iter()
            .filter(|(n, _)| {
                path == n
                    || path
                        .strip_prefix(n.as_str())
                        .is_some_and(|r| r.starts_with('.'))
            })
            .max_by_key(|(n, _)| n.len())
            .ok_or_else(|| DesignError::NoSuchRoot(path.to_owned()))?;
        let rest = path[root_name.len()..].trim_start_matches('.');
        let mut hier = HierPath {
            root: *root_key,
            insts: Vec::new(),
        };
        let cur = self.module(root_key)?;
        let target = self.resolve_walk(path, &cur, rest, &mut hier, Target::Module(*root_key))?;
        Ok(Resolved { hier, target })
    }

    fn resolve_walk(
        &self,
        path: &str,
        cur: &Arc<ModuleDb>,
        rest: &str,
        hier: &mut HierPath,
        target: Target,
    ) -> Result<Target, DesignError> {
        if rest.is_empty() {
            return Ok(target);
        }
        let not_found = || DesignError::PathNotFound {
            path: path.to_owned(),
            rest: rest.to_owned(),
        };
        let mut cands: Vec<(bool, usize, usize)> = Vec::new(); // (legacy, label len, inst idx)
        for (i, inst) in cur.instances.iter().enumerate() {
            let name = cur.string(inst.name);
            let gen_path = cur.string(inst.gen_path);
            let mut labels = vec![(false, name.to_owned())];
            if !gen_path.is_empty() {
                labels.push((false, gen_path.to_owned()));
                labels.push((true, format!("{gen_path}.{name}")));
            }
            for (legacy, l) in labels {
                let ok = rest == l
                    || rest
                        .strip_prefix(l.as_str())
                        .is_some_and(|r| r.starts_with('.'));
                if ok && !cands.contains(&(legacy, l.len(), i)) {
                    cands.push((legacy, l.len(), i));
                }
            }
        }
        // Non-legacy labels first (longest first); legacy `gen_path.name` only as fallback.
        cands.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let mut last_err = None;
        for (_, len, i) in cands {
            let rest2 = rest[len..].trim_start_matches('.');
            hier.insts.push(InstId(i as u32));
            let r = match cur.instances[i].child {
                ChildRef::Resolved { key, .. } => self
                    .module(&key)
                    .and_then(|m| self.resolve_walk(path, &m, rest2, hier, Target::Module(key))),
                ChildRef::Unresolved { def_name } => {
                    if rest2.is_empty() {
                        Ok(Target::Unresolved {
                            def_name: cur.string(def_name).to_owned(),
                        })
                    } else {
                        Err(DesignError::PathNotFound {
                            path: path.to_owned(),
                            rest: rest2.to_owned(),
                        })
                    }
                }
            };
            match r {
                Ok(t) => return Ok(t),
                Err(e) => {
                    hier.insts.pop();
                    last_err.get_or_insert(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(not_found))
    }

    /// Module key at each level of `hier` (`len == insts.len() + 1`); `None` past an unresolved
    /// child (only possible at the last position).
    pub fn module_chain(&self, hier: &HierPath) -> Result<Vec<Option<ModuleKey>>, DesignError> {
        let mut chain = vec![Some(hier.root)];
        let mut cur = Some(self.module(&hier.root)?);
        for inst in &hier.insts {
            let db =
                cur.ok_or_else(|| DesignError::Corrupt("path through unresolved child".into()))?;
            let i = db
                .instances
                .get(inst.idx())
                .ok_or_else(|| DesignError::Corrupt("instance id out of range".into()))?;
            match i.child {
                ChildRef::Resolved { key, .. } => {
                    chain.push(Some(key));
                    cur = Some(self.module(&key)?);
                }
                ChildRef::Unresolved { .. } => {
                    chain.push(None);
                    cur = None;
                }
            }
        }
        Ok(chain)
    }

    /// Dotted display path of `hier`.
    pub fn path_string(&self, hier: &HierPath) -> Result<String, DesignError> {
        let root = self
            .roots
            .iter()
            .find(|(_, k)| *k == hier.root)
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| hier.root.to_hex());
        let mut s = root;
        let mut cur = self.module(&hier.root)?;
        for inst in &hier.insts {
            let i = cur
                .instances
                .get(inst.idx())
                .ok_or_else(|| DesignError::Corrupt("instance id out of range".into()))?;
            s.push('.');
            s.push_str(cur.string(i.name));
            if let ChildRef::Resolved { key, .. } = i.child {
                cur = self.module(&key)?;
            }
        }
        Ok(s)
    }
}
