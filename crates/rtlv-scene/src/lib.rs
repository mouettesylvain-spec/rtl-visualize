//! rtlv-scene: glue between the design database, the heuristics and the layout engine.
//!
//! `SceneBuilder::build_scene(&HierPath)` produces everything the app needs to show one
//! module: a renderer [`rtlv_render::Scene`] (children as boxes, bundled ports and edges,
//! rails for global nets), the layout result and an id map for info/trace/search.
//! Layouts are cached per `(ModuleKey, conventions fingerprint, expand state, options)`, so all
//! instances of one module share one layout. The builder is `Send + Sync` and has no global state.
#![deny(unsafe_code)]

mod build;
mod emit;
mod info;
mod logic;
mod metrics;
mod model;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use rtlv_db::{ChildRef, Design, HierPath, InstId, ModuleKey};
use rtlv_heur::ConventionSet;
use rtlv_layout::Placed;
use rtlv_render::{Id, Scene};

pub use build::ModuleLayout;
pub use model::*;

use build::{Ctx, compute_layout};

/// The scene of one focus module.
pub struct ModuleScene {
    pub render_scene: Scene,
    pub placed: Arc<Placed>,
    pub ids: IdMap,
    /// Instance path of the focus module.
    pub hier: HierPath,
    pub layout: Arc<ModuleLayout>,
    pub(crate) ctx: Arc<Ctx>,
}

/// Cache statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SceneStats {
    /// Layouts actually computed.
    pub layouts_computed: usize,
    /// `build_scene` calls served from the layout cache.
    pub cache_hits: usize,
    pub cache_entries: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    module: ModuleKey,
    conventions: [u8; 32],
    expand: [u8; 16],
    options: [u8; 16],
}

pub struct SceneBuilder {
    design: Arc<Design>,
    conv: Arc<ConventionSet>,
    fingerprint: [u8; 32],
    opts: RwLock<SceneOptions>,
    cache: Mutex<HashMap<CacheKey, Arc<OnceLock<Arc<ModuleLayout>>>>>,
    computed: AtomicUsize,
    hits: AtomicUsize,
    /// First (smallest) instance path seen per loaded module key.
    loaded: Mutex<BTreeMap<ModuleKey, HierPath>>,
}

impl SceneBuilder {
    pub fn new(design: Arc<Design>, conv: ConventionSet, opts: SceneOptions) -> Self {
        let fingerprint = conv.fingerprint();
        SceneBuilder {
            design,
            conv: Arc::new(conv),
            fingerprint,
            opts: RwLock::new(opts),
            cache: Mutex::new(HashMap::new()),
            computed: AtomicUsize::new(0),
            hits: AtomicUsize::new(0),
            loaded: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn design(&self) -> &Arc<Design> {
        &self.design
    }

    pub fn options(&self) -> SceneOptions {
        self.opts.read().unwrap().clone()
    }

    pub fn set_options(&self, o: SceneOptions) {
        *self.opts.write().unwrap() = o;
    }

    /// Flip the expand state of a bundle; returns `true` if it is now expanded.
    /// The next `build_scene` re-lays out (the cache key includes the expand state).
    pub fn toggle(&self, key: &ExpandKey) -> bool {
        let mut o = self.opts.write().unwrap();
        if !o.expanded.remove(key) {
            o.expanded.insert(key.clone());
            true
        } else {
            false
        }
    }

    pub fn set_expanded(&self, key: &ExpandKey, expanded: bool) {
        let mut o = self.opts.write().unwrap();
        if expanded {
            o.expanded.insert(key.clone());
        } else {
            o.expanded.remove(key);
        }
    }

    pub fn is_expanded(&self, key: &ExpandKey) -> bool {
        self.opts.read().unwrap().expanded.contains(key)
    }

    /// Collapse every bundle.
    pub fn collapse_all(&self) {
        self.opts.write().unwrap().expanded.clear();
    }

    pub fn stats(&self) -> SceneStats {
        SceneStats {
            layouts_computed: self.computed.load(Ordering::Relaxed),
            cache_hits: self.hits.load(Ordering::Relaxed),
            cache_entries: self.cache.lock().unwrap().len(),
        }
    }

    /// Drop all cached layouts (e.g. after the design was rebuilt).
    pub fn clear_cache(&self) {
        self.cache.lock().unwrap().clear();
    }

    /// Module key of the instance path `hier` (error for unresolved children).
    fn key_of(&self, hier: &HierPath) -> Result<ModuleKey, SceneError> {
        let chain = self.design.module_chain(hier)?;
        match chain.last().copied().flatten() {
            Some(k) => Ok(k),
            None => {
                let mut def = String::new();
                if let Some(last) = hier.insts.last() {
                    let mut parent = hier.clone();
                    parent.insts.pop();
                    if let Some(Some(pk)) = self.design.module_chain(&parent)?.last() {
                        let db = self.design.module(pk)?;
                        if let ChildRef::Unresolved { def_name } = db.instances[last.idx()].child {
                            def = db.string(def_name).to_string();
                        }
                    }
                }
                Err(SceneError::Unresolved(def))
            }
        }
    }

    fn cache_key(&self, ctx: &Ctx, key: &ModuleKey) -> Result<CacheKey, SceneError> {
        let db = self.design.module(key)?;
        let mut rel: Vec<ModuleKey> = vec![*key];
        for i in &db.instances {
            if let ChildRef::Resolved { key, .. } = i.child {
                rel.push(key);
            }
        }
        rel.sort();
        rel.dedup();
        let mut h = blake3::Hasher::new();
        for e in &ctx.opts.expanded {
            if rel.binary_search(&e.module).is_ok() {
                h.update(e.module.0.as_slice());
                h.update(e.bundle.as_bytes());
                h.update(&[0]);
            }
        }
        let expand: [u8; 16] = h.finalize().as_bytes()[..16].try_into().unwrap();
        let o = &ctx.opts;
        let desc = format!(
            "{} {} {} {:?} {:?} {}",
            o.apply_conventions,
            o.collapse_typed,
            o.follow_assigns,
            o.global,
            o.layout,
            o.max_chips
        );
        let options: [u8; 16] = blake3::hash(desc.as_bytes()).as_bytes()[..16]
            .try_into()
            .unwrap();
        Ok(CacheKey {
            module: *key,
            conventions: self.fingerprint,
            expand,
            options,
        })
    }

    /// Layout (cached) of the module `key` under the current options.
    fn layout_for(&self, ctx: &Ctx, key: &ModuleKey) -> Result<Arc<ModuleLayout>, SceneError> {
        let ck = self.cache_key(ctx, key)?;
        let cell = self.cache.lock().unwrap().entry(ck).or_default().clone();
        if let Some(l) = cell.get() {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(l.clone());
        }
        let l = Arc::new(compute_layout(ctx, key)?);
        if cell.set(l.clone()).is_ok() {
            self.computed.fetch_add(1, Ordering::Relaxed);
            Ok(l)
        } else {
            self.hits.fetch_add(1, Ordering::Relaxed);
            Ok(cell.get().unwrap().clone())
        }
    }

    /// Build the scene showing `hier` as the focus module: its children as boxes (one level),
    /// its boundary ports, bundles, edges and rails.
    pub fn build_scene(&self, hier: &HierPath) -> Result<ModuleScene, SceneError> {
        let key = self.key_of(hier)?;
        let ctx = Arc::new(Ctx {
            design: self.design.clone(),
            conv: self.conv.clone(),
            opts: self.options(),
        });
        let layout = self.layout_for(&ctx, &key)?;
        let db = self.design.module(&key)?;
        let name = info::display_path(&self.design, hier)?;
        let em = emit::emit(&layout, &db, &name);
        {
            let mut l = self.loaded.lock().unwrap();
            let mut note = |k: ModuleKey, h: &HierPath| {
                l.entry(k)
                    .and_modify(|e| {
                        if h < e {
                            *e = h.clone();
                        }
                    })
                    .or_insert_with(|| h.clone());
            };
            note(key, hier);
            let mut seen: Vec<ModuleKey> = Vec::new();
            for (i, inst) in db.instances.iter().enumerate() {
                if let ChildRef::Resolved { key: ck, .. } = inst.child
                    && !seen.contains(&ck)
                {
                    seen.push(ck);
                    let mut h = hier.clone();
                    h.insts.push(InstId(i as u32));
                    note(ck, &h);
                }
            }
        }
        Ok(ModuleScene {
            render_scene: em.scene,
            placed: layout.placed.clone(),
            ids: em.ids,
            hier: hier.clone(),
            layout,
            ctx,
        })
    }

    /// Scene of the design's first root.
    pub fn build_root(&self) -> Result<ModuleScene, SceneError> {
        let (_, key) = self
            .design
            .roots()
            .first()
            .cloned()
            .ok_or_else(|| SceneError::Unresolved("<no root>".into()))?;
        self.build_scene(&HierPath {
            root: key,
            insts: vec![],
        })
    }

    pub fn info(&self, scene: &ModuleScene, id: Id) -> Option<NodeInfo> {
        scene.info(id)
    }

    pub fn trace(&self, scene: &ModuleScene, id: Id) -> Result<Highlight, SceneError> {
        scene.trace(id)
    }

    /// Case-insensitive substring search over instance names, module names, ports and nets of
    /// every module loaded so far (focus modules and their direct children). Best matches
    /// (exact, prefix, substring) first; at most `limit` hits.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        info::search(
            &self.design,
            &self.loaded.lock().unwrap().clone(),
            query,
            limit,
        )
    }
}

impl ModuleScene {
    /// Expand keys of the bundles an id represents (a bundle pill, or the bundle ends of a
    /// bundled edge); empty for everything else.
    pub fn expand_keys(&self, id: Id) -> Vec<ExpandKey> {
        match self.ids.get(id) {
            Some(IdTarget::Bundle { module, key, .. }) => vec![ExpandKey {
                module: *module,
                bundle: key.clone(),
            }],
            Some(IdTarget::Edge { group }) => {
                let g = &self.layout.groups[*group];
                let mut v = Vec::new();
                for (n, i) in [g.src, g.dst] {
                    let node = &self.layout.nodes[n as usize];
                    if let build::ItemBody::Bundle { key, .. } = &node.items[i as usize].body {
                        v.push(ExpandKey {
                            module: node.child.unwrap_or(self.layout.key),
                            bundle: key.clone(),
                        });
                    }
                }
                v
            }
            _ => vec![],
        }
    }

    /// Instance-level merged edges of the focus module (`merge_parallel_edges`).
    pub fn merged_edges(&self) -> &[rtlv_heur::InstanceEdge] {
        &self.layout.merged
    }

    /// Global nets drawn as rails: `(net name, connected instances)`.
    pub fn rails(&self) -> Vec<(String, usize)> {
        self.layout
            .rails
            .iter()
            .map(|r| (r.name.clone(), r.insts.len()))
            .collect()
    }

    /// Bundled (merged) edges: `(count, src label, dst label)`.
    pub fn bundled_edges(&self) -> Vec<(usize, String, String)> {
        self.layout
            .groups
            .iter()
            .filter(|g| g.bundled)
            .map(|g| {
                let l = |p: (u32, u32)| {
                    self.layout.nodes[p.0 as usize].items[p.1 as usize]
                        .label
                        .clone()
                };
                (g.signals.len(), l(g.src), l(g.dst))
            })
            .collect()
    }

    /// Ids of every module box (children) in the scene.
    pub fn box_ids(&self) -> Vec<Id> {
        self.render_scene
            .modules
            .iter()
            .skip(1)
            .map(|m| m.id)
            .collect()
    }
}
