//! rtlv-scene: glue between the design database, the heuristics and the layout engine.
//!
//! `SceneBuilder::build_scene(&HierPath)` produces everything the app needs to show one
//! module: a renderer [`rtlv_render::Scene`] (children as boxes, bundled ports and edges,
//! rails for global nets), the layout result and an id map for info/trace/search.
//! Layouts are cached per `(ModuleKey, conventions fingerprint, expand state, options)`, so all
//! instances of one module share one layout. The builder is `Send + Sync` and has no global state.
#![deny(unsafe_code)]

mod arrange;
mod build;
mod diff;
mod emit;
mod groups;
mod hint;
mod info;
mod issues;
mod logic;
mod marks;
mod metrics;
mod model;
mod params;
mod select;
mod tb;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use rtlv_db::{ChildRef, Design, HierPath, InstId, ModuleDb, ModuleKey};
use rtlv_heur::{ConventionSet, GroupPrefs};
use rtlv_layout::Placed;
use rtlv_render::{Id, Scene};

pub use arrange::{Arrangement, LAYOUT_FILE, Positions};
pub use build::ModuleLayout;
pub use diff::{
    Delta, ItemCounts, LogicLink, ModuleChanges, NamePath, PinRef, SceneChanges, diff_module,
};
pub use groups::{GroupHit, GroupView};
pub use hint::{LayoutHint, LayoutHints};
pub use issues::{DesignIssues, Issue, IssueFocus, IssueKind, IssueSubject, ModuleIssues, RefSeed};
pub use marks::{Mark, Severity};
pub use model::*;
pub use params::summarize_param;
pub use select::{Merge, ModulePorts, PortDesc, PortRefs};
pub use tb::{
    TbChanges, TbError, TbScene, TbSceneBuilder, TbTarget, TbWire, diff_tree, family_paint,
    tb_kind_index,
};

use build::{Ctx, compute_layout};
use marks::ConnCache;

/// The scene of one focus module.
pub struct ModuleScene {
    pub render_scene: Scene,
    pub placed: Arc<Placed>,
    pub ids: IdMap,
    /// Instance path of the focus module.
    pub hier: HierPath,
    pub layout: Arc<ModuleLayout>,
    pub(crate) ctx: Arc<Ctx>,
    db: Arc<ModuleDb>,
    /// Display path of the focus module.
    pub(crate) path: String,
    positions: Positions,
    movable: Vec<(String, Id, [f32; 4])>,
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
    /// Order hint of the module definition (zero without one).
    hint: [u8; 16],
    /// Group preferences and expanded groups of the definition.
    groups: [u8; 16],
}

/// Expanded instance groups (ADR-0015) per module definition name: group ids. Personal state
/// (the session file); groups are collapsed unless listed.
pub type GroupExpansion = BTreeMap<String, BTreeSet<String>>;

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
    /// User positions, applied on top of the cached layouts.
    arrangement: RwLock<Arrangement>,
    /// Order hints by definition name, with their content hash.
    hints: RwLock<BTreeMap<String, Hinted>>,
    /// Layout of the scene last built per definition name.
    latest: Mutex<BTreeMap<String, Arc<ModuleLayout>>>,
    /// Connectivity per module (markers and issues).
    conn: Arc<ConnCache>,
    /// Expanded instance groups.
    open_groups: RwLock<GroupExpansion>,
}

type Hinted = ([u8; 16], Arc<LayoutHint>);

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
            arrangement: RwLock::new(Arrangement::default()),
            hints: RwLock::new(BTreeMap::new()),
            latest: Mutex::new(BTreeMap::new()),
            conn: Arc::default(),
            open_groups: RwLock::new(GroupExpansion::new()),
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

    /// All user positions (what the project file holds).
    pub fn arrangement(&self) -> Arrangement {
        self.arrangement.read().unwrap().clone()
    }

    /// Replaces all user positions (project file loaded, undo).
    pub fn set_arrangement(&self, a: Arrangement) {
        *self.arrangement.write().unwrap() = a;
    }

    /// Pins one item of the module definition `def_name`; see [`Arrangement`] for the keys.
    pub fn set_position(&self, def_name: &str, key: &str, pos: [f32; 2]) {
        self.arrangement.write().unwrap().set(def_name, key, pos);
    }

    // ---- instance groups (ADR-0015) -------------------------------------------------------

    /// User groups and dismissed auto groups of `def_name` (part of the arrangement, i.e. the
    /// project file).
    pub fn group_prefs(&self, def_name: &str) -> GroupPrefs {
        self.arrangement
            .read()
            .unwrap()
            .group_prefs(def_name)
            .cloned()
            .unwrap_or_default()
    }

    /// Makes a user group of the instances named `members` (instance display names, see
    /// [`ModuleScene::instance_names`]) of the module definition `def_name`, called `name` or,
    /// if `None`, the first free "group", "group 2", ... Members are taken out of other user
    /// groups. Returns the new group id (`user:<name>`), `None` without members. The next
    /// `build_scene` shows it (collapsed unless its id is expanded).
    pub fn create_group(
        &self,
        def_name: &str,
        name: Option<&str>,
        members: &[String],
    ) -> Option<String> {
        if members.is_empty() {
            return None;
        }
        let mut a = self.arrangement.write().unwrap();
        let mut prefs = a.group_prefs(def_name).cloned().unwrap_or_default();
        let name = match name {
            Some(n) if !n.trim().is_empty() => n.trim().to_string(),
            _ => prefs.unused_name("group"),
        };
        let id = prefs.add_user_group(&name, members);
        a.set_group_prefs(def_name, prefs);
        Some(id)
    }

    /// "Ungroup": deletes a user group, or dismisses an auto group (it stays dismissed until
    /// "reset layout"). Also forgets its expanded state. `false` if `id` is not a group id.
    pub fn ungroup(&self, def_name: &str, id: &str) -> bool {
        if !(id.starts_with("user:") || id.starts_with("auto:")) {
            return false;
        }
        let mut a = self.arrangement.write().unwrap();
        let mut prefs = a.group_prefs(def_name).cloned().unwrap_or_default();
        prefs.ungroup(id);
        a.set_group_prefs(def_name, prefs);
        a.remove(def_name, id);
        drop(a);
        self.set_group_expanded(def_name, id, false);
        true
    }

    /// Expanded groups of every definition (what the session file keeps).
    pub fn expanded_groups(&self) -> GroupExpansion {
        self.open_groups.read().unwrap().clone()
    }

    /// Replaces the expanded groups (session loaded).
    pub fn set_expanded_groups(&self, e: GroupExpansion) {
        let mut e = e;
        e.retain(|_, v| !v.is_empty());
        *self.open_groups.write().unwrap() = e;
    }

    pub fn is_group_expanded(&self, def_name: &str, id: &str) -> bool {
        self.open_groups
            .read()
            .unwrap()
            .get(def_name)
            .is_some_and(|s| s.contains(id))
    }

    pub fn set_group_expanded(&self, def_name: &str, id: &str, expanded: bool) {
        let mut o = self.open_groups.write().unwrap();
        if expanded {
            o.entry(def_name.to_string())
                .or_default()
                .insert(id.to_string());
        } else if let Some(s) = o.get_mut(def_name) {
            s.remove(id);
            if s.is_empty() {
                o.remove(def_name);
            }
        }
    }

    /// Expands a collapsed group or collapses an expanded one; `true` if it is now expanded.
    pub fn toggle_group(&self, def_name: &str, id: &str) -> bool {
        let now = !self.is_group_expanded(def_name, id);
        self.set_group_expanded(def_name, id, now);
        now
    }

    /// "Reset layout" for one module definition: forgets user positions, user groups and
    /// dismissed groups, and the order hint, so the next scene is the plain automatic layout.
    /// `true` if there was any.
    pub fn reset_positions(&self, def_name: &str) -> bool {
        let arranged = self.arrangement.write().unwrap().reset(def_name);
        self.clear_hint(def_name) || arranged
    }

    /// Makes later layouts of the module definition `def_name` keep the order of an earlier one
    /// (typically [`ModuleScene::layout_hint`] of the scene shown before a rebuild). The hint is
    /// part of the layout cache key. An empty hint removes it. User positions still apply on top.
    pub fn set_hint(&self, def_name: &str, hint: LayoutHint) {
        let mut h = self.hints.write().unwrap();
        if hint.is_empty() {
            h.remove(def_name);
        } else {
            h.insert(def_name.to_string(), (hint.digest(), Arc::new(hint)));
        }
    }

    /// The hint set for `def_name`.
    pub fn hint(&self, def_name: &str) -> Option<LayoutHint> {
        let h = self.hints.read().unwrap();
        h.get(def_name).map(|h| h.1.as_ref().clone())
    }

    /// Forgets the order of one definition; `true` if a hint had been set for it.
    pub fn clear_hint(&self, def_name: &str) -> bool {
        self.latest.lock().unwrap().remove(def_name);
        self.hints.write().unwrap().remove(def_name).is_some()
    }

    /// What to hand to the builder of a rebuilt design ([`SceneBuilder::set_hints`]): per
    /// definition the order of the scene last built here, else the hint that was set.
    pub fn hints(&self) -> LayoutHints {
        let mut out: LayoutHints = self
            .hints
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.1.as_ref().clone()))
            .collect();
        for (def, l) in self.latest.lock().unwrap().iter() {
            out.insert(def.clone(), LayoutHint::of(&l.nodes, &l.order));
        }
        out
    }

    /// Sets a hint for every definition in `hints` (others are kept).
    pub fn set_hints(&self, hints: LayoutHints) {
        for (def, h) in hints {
            self.set_hint(&def, h);
        }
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
        self.conn.clear();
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

    fn cache_key(
        &self,
        ctx: &Ctx,
        key: &ModuleKey,
        db: &ModuleDb,
        hint: Option<&Hinted>,
    ) -> Result<CacheKey, SceneError> {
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
            "{} {} {} {:?} {:?} {} {}",
            o.apply_conventions,
            o.collapse_typed,
            o.follow_assigns,
            o.global,
            o.layout,
            o.max_chips,
            o.markers
        );
        let options: [u8; 16] = blake3::hash(desc.as_bytes()).as_bytes()[..16]
            .try_into()
            .unwrap();
        let groups = format!("{:?} {:?}", ctx.prefs, ctx.open_groups);
        let groups: [u8; 16] = blake3::hash(groups.as_bytes()).as_bytes()[..16]
            .try_into()
            .unwrap();
        Ok(CacheKey {
            module: *key,
            conventions: self.fingerprint,
            expand,
            options,
            hint: hint.map_or([0; 16], |h| h.0),
            groups,
        })
    }

    /// Layout (cached) of the module `key` under the current options.
    fn layout_for(&self, ctx: &Ctx, key: &ModuleKey) -> Result<Arc<ModuleLayout>, SceneError> {
        let db = self.design.module(key)?;
        let hint = self.hints.read().unwrap().get(db.def_name()).cloned();
        let ck = self.cache_key(ctx, key, &db, hint.as_ref())?;
        let cell = self.cache.lock().unwrap().entry(ck).or_default().clone();
        if let Some(l) = cell.get() {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(l.clone());
        }
        let hint = hint.as_ref().map(|h| h.1.as_ref());
        let l = Arc::new(compute_layout(ctx, key, hint)?);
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
        let db = self.design.module(&key)?;
        let ctx = Arc::new(Ctx {
            design: self.design.clone(),
            conv: self.conv.clone(),
            opts: self.options(),
            conn: self.conn.clone(),
            prefs: self.group_prefs(db.def_name()),
            open_groups: self
                .open_groups
                .read()
                .unwrap()
                .get(db.def_name())
                .cloned()
                .unwrap_or_default(),
        });
        let layout = self.layout_for(&ctx, &key)?;
        let name = info::display_path(&self.design, hier)?;
        self.latest
            .lock()
            .unwrap()
            .insert(db.def_name().to_string(), layout.clone());
        let positions = self
            .arrangement
            .read()
            .unwrap()
            .positions(db.def_name())
            .cloned()
            .unwrap_or_default();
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
        Ok(ModuleScene::assemble(
            layout,
            ctx,
            db,
            name,
            hier.clone(),
            positions,
            false,
        ))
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
    fn assemble(
        layout: Arc<ModuleLayout>,
        ctx: Arc<Ctx>,
        db: Arc<ModuleDb>,
        path: String,
        hier: HierPath,
        positions: Positions,
        live: bool,
    ) -> ModuleScene {
        let em = emit::emit(&layout, &db, &path, &positions, live);
        ModuleScene {
            render_scene: em.scene,
            placed: layout.placed.clone(),
            ids: em.ids,
            movable: em.movable,
            hier,
            layout,
            ctx,
            db,
            path,
            positions,
        }
    }

    /// Definition name of the focus module (the key of its arrangement).
    pub fn def_name(&self) -> &str {
        self.db.def_name()
    }

    /// Where this scene's automatic layout put everything, by name: pass it to the builder of
    /// the next version of the design ([`SceneBuilder::set_hint`]) to keep the drawing stable.
    /// User positions are not part of it.
    pub fn layout_hint(&self) -> LayoutHint {
        LayoutHint::of(&self.layout.nodes, &self.layout.order)
    }

    /// Lowest zoom (logical px per world unit) at which every name is shown; 0 = any. When
    /// the fit zoom is below it the module cannot be read as a whole: use
    /// `Camera::fit_legible` for the first view.
    pub fn legible_zoom(&self) -> f32 {
        self.render_scene.legible_zoom
    }

    /// The user positions this scene was built with.
    pub fn positions(&self) -> &Positions {
        &self.positions
    }

    /// Key of what a drag starting on `id` moves: the box owning it, or the boundary tag.
    /// `None` for wires, rails, the focus frame and the background.
    pub fn drag_key(&self, id: Id) -> Option<&str> {
        self.ids.drag.get(&id).map(String::as_str)
    }

    /// Current rectangle `[x, y, w, h]` of a draggable item; its position is the first two.
    pub fn item_rect(&self, key: &str) -> Option<[f32; 4]> {
        self.movable.iter().find(|m| m.0 == key).map(|m| m.2)
    }

    /// Every draggable item with its id and current rectangle.
    pub fn movable(&self) -> &[(String, Id, [f32; 4])] {
        &self.movable
    }

    /// This scene with item `key` at `pos`: one frame of a live drag. Only the affected wires
    /// are rerouted; no database access or layout, so it may run on the UI thread. Ids are those
    /// of `self`. The result is flagged live (the renderer shows it without a swap animation);
    /// on release store the position with `SceneBuilder::set_position`.
    pub fn moved(&self, key: &str, pos: [f32; 2]) -> ModuleScene {
        let mut positions = self.positions.clone();
        if pos.iter().all(|v| v.is_finite()) {
            positions.insert(key.to_string(), pos);
        }
        ModuleScene::assemble(
            self.layout.clone(),
            self.ctx.clone(),
            self.db.clone(),
            self.path.clone(),
            self.hier.clone(),
            positions,
            true,
        )
    }

    /// Expand keys of the bundles an id represents (a bundle pill, or the bundle ends of a
    /// bundled edge); empty for everything else.
    pub fn expand_keys(&self, id: Id) -> Vec<ExpandKey> {
        match self.ids.get(id) {
            // a merge belongs to the focus module whichever box shows the connector
            Some(IdTarget::Bundle { module, key, .. }) => vec![ExpandKey {
                module: if key.starts_with("dense:") {
                    self.layout.key
                } else {
                    *module
                },
                bundle: key.clone(),
            }],
            Some(IdTarget::Edge { group }) => {
                let g = &self.layout.groups[*group];
                if let Some(k) = &g.dense {
                    return vec![ExpandKey {
                        module: self.layout.key,
                        bundle: k.clone(),
                    }];
                }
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
