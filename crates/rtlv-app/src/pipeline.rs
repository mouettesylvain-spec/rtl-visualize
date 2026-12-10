//! Background work: the design build thread and the scene service thread.
//! The UI thread only sends requests and polls responses; nothing here blocks a frame.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rtlv_db::{
    ChildRef, ConnFlagKind, Design, DriverKind, DriverSource, EndpointKind, HierPath, InstId,
    ModuleDb, ModuleIndex, ModuleKey, NetId, PortId, RefOwner, RefRole, SrcSpan, TraceEndpoint,
};
use rtlv_frontend::{FrontendError, Severity, SlangConfig, build_design_incremental};
use rtlv_heur::{
    ConventionSet, RuleCandidate, SuggestOptions, Suggestion, ViewOptions, build_view,
    infer_rule_for_ports, suggest,
};
use rtlv_render::Id;
use rtlv_scene::{
    Arrangement, DesignIssues, ExpandKey, Hit, HitKind, IdTarget, LayoutHints, ModuleChanges,
    ModuleIssues, ModuleScene, NamePath, NodeInfo, RefSeed, SceneBuilder, SceneChanges,
    SceneOptions, diff_module,
};

use crate::code::{self, CodeData, SourceCache, SourceContext};
use crate::remap;
use crate::state::{DiagLine, NodePath, SearchEntry};

// ---------------------------------------------------------------- build

/// Expand key of the tag standing for many unused nets (markers, ADR-0011).
pub const UNUSED_STUBS: &str = "dense:<unconnected>";

/// Where the design comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A design directory (containing `index.json`) or the index file itself.
    Design(PathBuf),
    /// Run the frontend (slang) incrementally into `cache`.
    Sv {
        files: Vec<PathBuf>,
        filelists: Vec<PathBuf>,
        incdirs: Vec<PathBuf>,
        defines: Vec<(String, Option<String>)>,
        top: String,
        cache: PathBuf,
    },
}

pub enum BuildMsg {
    Progress(String),
    Done {
        design: Arc<Design>,
        index: PathBuf,
        summary: String,
    },
    Failed {
        message: String,
        diags: Vec<DiagLine>,
    },
}

/// Convert a frontend error to the message + diagnostics shown in the error panel.
pub fn failure_from(e: &FrontendError) -> BuildMsg {
    let diags = match e {
        FrontendError::Slang { diagnostics } => diagnostics
            .iter()
            .map(|d| DiagLine {
                severity: match d.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    Severity::Note => "note",
                }
                .to_owned(),
                text: d.to_string(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let message = match e {
        FrontendError::SlangNotFound { .. } => {
            format!("slang was not found. Install slang or set RTLV_SLANG to its path. ({e})")
        }
        _ => e.to_string(),
    };
    BuildMsg::Failed { message, diags }
}

pub fn index_path(p: &Path) -> PathBuf {
    if p.is_dir() {
        p.join("index.json")
    } else {
        p.to_owned()
    }
}

fn open_design(index: &Path, summary: String) -> BuildMsg {
    match Design::open(index) {
        Ok(d) => BuildMsg::Done {
            design: Arc::new(d),
            index: index.to_owned(),
            summary,
        },
        Err(e) => BuildMsg::Failed {
            message: format!("cannot open design {}: {e}", index.display()),
            diags: Vec::new(),
        },
    }
}

/// Synchronous body of the build thread (also used directly by tests).
pub fn run_source(src: &Source, progress: &dyn Fn(String)) -> BuildMsg {
    match src {
        Source::Design(p) => {
            progress(format!("opening {}", p.display()));
            open_design(&index_path(p), "opened".to_owned())
        }
        Source::Sv {
            files,
            filelists,
            incdirs,
            defines,
            top,
            cache,
        } => {
            progress(format!("running slang (top {top})"));
            let cfg = SlangConfig {
                files: files.clone(),
                filelists: filelists.clone(),
                incdirs: incdirs.clone(),
                defines: defines.clone(),
                top: Some(top.clone()),
                ..Default::default()
            };
            let t = Instant::now();
            match build_design_incremental(&cfg, cache, false) {
                Ok(st) => {
                    progress(format!("built {} modules, reused {}", st.built, st.reused));
                    let summary = format!(
                        "built {} / reused {} modules in {:.0} ms",
                        st.built,
                        st.reused,
                        t.elapsed().as_secs_f64() * 1e3
                    );
                    open_design(&st.index_path, summary)
                }
                Err(e) => failure_from(&e),
            }
        }
    }
}

/// Run `src` on a background thread; progress/results arrive on the returned channel.
pub fn spawn_build(src: Source, repaint: Option<egui::Context>) -> Receiver<BuildMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let poke = |r: &Option<egui::Context>| {
            if let Some(c) = r {
                c.request_repaint();
            }
        };
        let txp = tx.clone();
        let rp = repaint.clone();
        let res = run_source(&src, &move |m| {
            let _ = txp.send(BuildMsg::Progress(m));
            poke(&rp);
        });
        let _ = tx.send(res);
        poke(&repaint);
    });
    rx
}

// ---------------------------------------------------------------- service

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildRow {
    pub inst: u32,
    pub name: String,
    pub resolved: bool,
    /// Definition name, known only for unresolved children (resolved ones are not loaded).
    pub def_name: Option<String>,
    /// The instance group holding this child (ADR-0015), shared by its members.
    pub group: Option<Arc<TreeGroup>>,
}

/// An instance group as the hierarchy tree shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeGroup {
    pub id: String,
    pub label: String,
    /// Definition name of the module that holds the group.
    pub parent_def: String,
    /// Definition of the members (empty: a user group mixing definitions).
    pub def: String,
    /// Members (`InstId.0`), in natural order of their names.
    pub members: Vec<u32>,
    pub user: bool,
}

/// A connection the frontend could not turn into nets ("expression not traced").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlagRow {
    pub port: String,
    pub kind: String,
    pub text: String,
    pub file: String,
    pub line: u32,
}

/// One matched bundle of the convention preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewBundle {
    pub name: String,
    pub kind: String,
    /// Expand key part (`kind:name`).
    pub key: String,
    pub role: String,
    pub members: Vec<String>,
    pub incomplete: bool,
    pub missing: Vec<String>,
    /// Rule name and layer priority (0 preset, 1 user, 2 workspace).
    pub rule: String,
    pub priority: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PreviewData {
    pub module: String,
    /// Hex key of the module definition (expand state is remembered per definition).
    pub module_key: String,
    pub bundles: Vec<PreviewBundle>,
    pub unbundled: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowRole {
    Driver,
    Load,
    Unresolved,
}

/// One endpoint of a signal trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceRow {
    pub role: RowRole,
    /// Hierarchical path incl. pin / port name, generate-aware (`top.u_mid.g[0].u.d`).
    pub label: String,
    pub bits: String,
    pub file: String,
    pub line: u32,
    /// Column of the location (0 = unknown).
    pub col: u32,
    /// Node to jump to: instance path from the root.
    pub node: NodePath,
    /// `true` = select the node (instance pin); `false` = dive into it (driver in a module).
    pub select: bool,
    /// On the traced signal itself (reached through wires and ports only), as opposed to
    /// something it feeds through logic or registers.
    pub direct: bool,
    /// What stands for this endpoint in the scene shown after jumping to it.
    pub target: RowTarget,
}

/// The scene item of a trace row, relative to the module shown after activating the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RowTarget {
    #[default]
    None,
    /// A pin of a child box, or (`None`) a boundary port.
    Pin(Option<InstId>, rtlv_db::PortId),
    /// A net of the module.
    Net(NetId),
}

#[derive(Clone, Debug, Default)]
pub struct TraceResult {
    /// Items of the clicked scene on the wired signal (what the canvas lights by default).
    pub lit: HashSet<Id>,
    pub rows: Vec<TraceRow>,
    /// Hierarchical name of the traced signal (panel title).
    pub seed: String,
    /// What kind of thing was clicked: "port", "net", "bundle" or "bundled wire".
    pub what: String,
    /// Nets of the signal itself, connected through wires and ports, as
    /// `(instance path, net)`: enough to highlight it again in any scene.
    pub wired: Arc<BTreeSet<(NodePath, u32)>>,
    /// `wired` plus everything it feeds downstream through assigns and logic.
    pub nets: Arc<BTreeSet<(NodePath, u32)>>,
    /// Signal names carried by a merged "N signals" wire.
    pub members: Vec<String>,
    /// The signals the clicked item stands for, each with its name: the code panel shows one
    /// of them at a time.
    pub signals: Vec<(String, RefSeed)>,
    /// Index in `signals` of the one `code` is about.
    pub member: usize,
    /// The uses of that signal (filled in by the worker).
    pub code: Option<Arc<CodeData>>,
}

pub enum Req {
    Children(NodePath),
    Scene(NodePath),
    Info(NodePath),
    Search(String),
    Options {
        raw: bool,
        show_globals: bool,
    },
    /// Replace the set of expanded instance groups (ADR-0015).
    Groups(rtlv_scene::GroupExpansion),
    /// Replace the convention set (rebuilds the scene builder: new fingerprint, new cache keys).
    Conventions(ConventionSet),
    /// Replace the set of expanded bundles.
    Expanded(BTreeSet<ExpandKey>),
    /// Matched bundles of the module at `path` under a candidate `conv` (builder unchanged).
    Preview(NodePath, ConventionSet),
    /// Bundles of the module at `path` under the builder's current conventions.
    Bundles(NodePath),
    Trace(NodePath, Arc<ModuleScene>, Id),
    /// Trace a net of the scene's module; answered as `Resp::Trace` with the given item id.
    TraceNet(NodePath, Arc<ModuleScene>, NetId, Id),
    /// Find the signal `seed` names in the scene of the module at the path, and trace it
    /// (another version of the design). The string names the member shown in the code panel.
    Retrace(NodePath, remap::Seed, Option<String>),
    /// The code of member `.0` of the traced item (again, or for the first time).
    Code(usize, RefSeed),
    /// Where the sources are and how to tell that they changed.
    Sources(SourceContext),
    /// Switch the unconnected markers and stubs.
    Markers(bool),
    /// Layout hints carried over from an earlier worker.
    Hints(LayoutHints),
    /// Lay out this module definition from scratch again.
    ForgetHint(String),
    /// Unconnected items of the module at `path`.
    Issues(NodePath),
    /// Unconnected items of the whole design.
    DesignIssues,
    /// Highlight set of an already traced signal in another scene.
    Highlight(Arc<ModuleScene>, Arc<BTreeSet<(NodePath, u32)>>),
    /// What changed in the module at `path` below root `root` since the version `old`, and
    /// where that shows in its scene.
    Changes {
        root: usize,
        path: NodePath,
        old: Arc<Design>,
    },
    /// Replace the user arrangement (moved blocks).
    Arrangement(Arrangement),
    /// Grouping suggestions for the unbundled ports of the module at `path`.
    Suggest(NodePath),
    /// Rule candidates for these ports of a module definition (`seq` identifies the request).
    Infer {
        seq: u64,
        module: ModuleKey,
        ports: Vec<String>,
    },
}

/// One grouping suggestion with the names of its member ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestRow {
    pub suggestion: Suggestion,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SuggestData {
    /// Definition name of the module the ports belong to.
    pub module: String,
    pub rows: Vec<SuggestRow>,
}

pub enum Resp {
    Children(NodePath, Result<Vec<ChildRow>, String>),
    Scene(NodePath, Result<Arc<ModuleScene>, String>),
    Info(NodePath, Option<Box<NodeInfo>>, Vec<FlagRow>),
    Search(String, Vec<SearchEntry>),
    Preview(NodePath, [u8; 32], PreviewData),
    Bundles(NodePath, PreviewData),
    Trace(NodePath, Id, Box<TraceResult>),
    /// `None`: the signal does not exist any more.
    Retraced(Option<Box<Retraced>>),
    Highlight(Arc<ModuleScene>, HashSet<Id>),
    /// `None`: it cannot be told.
    Changes(usize, NodePath, Option<Box<Update>>),
    Suggest(NodePath, SuggestData),
    Inferred(u64, Result<Vec<RuleCandidate>, String>),
    Code(usize, RefSeed, Arc<CodeData>),
    Issues(NodePath, Result<Arc<ModuleIssues>, String>),
    DesignIssues(Result<Arc<DesignIssues>, String>),
}

/// Layout orders the worker knows, readable by the UI.
#[derive(Debug, Default)]
pub struct Hinting {
    /// Per definition, the order of the scene last shown.
    pub all: LayoutHints,
    /// Definitions laid out under a hint (they can be reset to the plain layout).
    pub set: BTreeSet<String>,
}

/// How one module differs from its previous version.
pub struct Update {
    pub changes: ModuleChanges,
    /// In the ids of its scene (under the options of the worker).
    pub marks: SceneChanges,
    /// Generate-aware dotted path of the module.
    pub label: String,
}

fn update(builder: &SceneBuilder, old: &Design, root: usize, path: &NodePath) -> Option<Update> {
    let design = builder.design();
    let hier = hier_of(design, root, path)?;
    let sc = builder.build_scene(&hier).ok()?;
    let name = NamePath::of(design, &sc.hier).ok()?;
    let changes = diff_module(old, design, &name, &builder.options()).ok()?;
    Some(Update {
        marks: sc.mark_changes(&changes)?,
        label: hier_label(design, &hier),
        changes,
    })
}

/// A trace carried over to a new design.
pub struct Retraced {
    pub path: NodePath,
    /// Scene of `path` and the traced item in it.
    pub origin: Arc<ModuleScene>,
    pub id: Id,
    /// The net, for a trace that came from a search.
    pub net: Option<NetId>,
    pub result: TraceResult,
}

fn retrace(
    builder: &SceneBuilder,
    root: usize,
    path: NodePath,
    seed: &remap::Seed,
) -> Option<Retraced> {
    let design = builder.design();
    let sc = Arc::new(builder.build_scene(&hier_of(design, root, &path)?).ok()?);
    let (id, net) = remap::locate(design, &sc, seed)?;
    let result = match net {
        Some(n) => trace_net(design, &sc, n),
        None => trace_item(design, &sc, id),
    };
    Some(Retraced {
        path,
        id,
        net,
        result: result.ok()?,
        origin: sc,
    })
}

/// Handle to the scene worker thread.
pub struct Service {
    tx: Option<Sender<Req>>,
    rx: Receiver<Resp>,
    pending: usize,
    handle: Option<JoinHandle<()>>,
    design: Arc<Design>,
    hinting: Arc<Mutex<Hinting>>,
}

fn hier_of(design: &Design, root: usize, path: &NodePath) -> Option<HierPath> {
    let key = design.roots().get(root)?.1;
    Some(HierPath {
        root: key,
        insts: path.iter().map(|i| InstId(*i)).collect(),
    })
}

pub fn options_for(raw: bool, show_globals: bool) -> SceneOptions {
    options_with(SceneOptions::default(), raw, show_globals)
}

/// `base` with the raw/globals toggles applied (keeps the expanded set etc.).
pub fn options_with(base: SceneOptions, raw: bool, show_globals: bool) -> SceneOptions {
    let mut o = base;
    o.apply_conventions = true;
    o.collapse_typed = true;
    o.global = SceneOptions::default().global;
    if raw {
        o.apply_conventions = false;
        o.collapse_typed = false;
    }
    if !show_globals {
        // a threshold no net reaches and no name pattern: globals become ordinary wires
        o.global.k = usize::MAX;
        o.global.name_regexes.clear();
    }
    o
}

fn hit_entry(h: &Hit) -> SearchEntry {
    let kind = match h.kind {
        HitKind::Instance => "instance",
        HitKind::Module => "module",
        HitKind::Port => "port",
        HitKind::Net => "net",
    };
    SearchEntry {
        label: h.path.clone(),
        kind: kind.to_owned(),
        path: h.hier.insts.iter().map(|i| i.0).collect(),
        select: matches!(h.kind, HitKind::Instance | HitKind::Module) && !h.hier.insts.is_empty(),
        net: h.net.filter(|_| h.kind == HitKind::Net).map(|n| n.0),
        component: None,
    }
}

/// The children of the module at `path`; with `groups`, their instance groups too (that needs
/// the child definitions' names: only asked once the module was drawn, which loaded them, so
/// expanding the tree stays lazy).
fn children(
    builder: &SceneBuilder,
    conv: &ConventionSet,
    root: usize,
    path: &NodePath,
    groups: bool,
) -> Result<Vec<ChildRow>, String> {
    let design = builder.design();
    let hier = hier_of(design, root, path).ok_or("no such root")?;
    let chain = design.module_chain(&hier).map_err(|e| e.to_string())?;
    let key = chain
        .last()
        .copied()
        .flatten()
        .ok_or_else(|| "unresolved module".to_owned())?;
    let db = design.module(&key).map_err(|e| e.to_string())?;
    let mut rows = db
        .instances
        .iter()
        .enumerate()
        .map(|(i, inst)| {
            let (resolved, def_name) = match &inst.child {
                ChildRef::Resolved { .. } => (true, None),
                ChildRef::Unresolved { def_name } => (false, Some(db.string(*def_name).to_owned())),
            };
            ChildRow {
                inst: i as u32,
                name: db.string(inst.name).to_owned(),
                resolved,
                def_name,
                group: None,
            }
        })
        .collect::<Vec<_>>();
    if !groups {
        return Ok(rows);
    }
    // the same groups as the module's scene: real child definition names, its preferences
    let defs: Vec<String> = db
        .instances
        .iter()
        .enumerate()
        .map(|(i, inst)| match &inst.child {
            ChildRef::Resolved { key, .. } => design
                .module(key)
                .map(|m| m.def_name().to_owned())
                .unwrap_or_else(|_| rtlv_heur::child_def_fallback(&db, InstId(i as u32))),
            ChildRef::Unresolved { def_name } => db.string(*def_name).to_owned(),
        })
        .collect();
    let parent_def = db.def_name().to_owned();
    let prefs = builder.group_prefs(&parent_def);
    for g in rtlv_heur::instance_groups_with_defs(&db, conv, &prefs, &defs) {
        let tg = Arc::new(TreeGroup {
            id: g.id,
            label: g.label,
            parent_def: parent_def.clone(),
            def: g.def,
            members: g.members.iter().map(|m| m.0).collect(),
            user: g.source == rtlv_heur::GroupSource::User,
        });
        for m in &tg.members {
            if let Some(r) = rows.get_mut(*m as usize) {
                r.group = Some(tg.clone());
            }
        }
    }
    Ok(rows)
}

/// Scene id of the focus module itself.
pub fn focus_id(sc: &ModuleScene) -> Option<rtlv_render::Id> {
    sc.render_scene.modules.iter().map(|m| m.id).find(|id| {
        matches!(
            sc.ids.get(*id),
            Some(rtlv_scene::IdTarget::Module { inst: None })
        )
    })
}

fn info(builder: &SceneBuilder, root: usize, path: &NodePath) -> Option<NodeInfo> {
    let design = builder.design();
    if path.is_empty() {
        let sc = builder.build_scene(&hier_of(design, root, path)?).ok()?;
        let id = focus_id(&sc)?;
        return sc.info(id);
    }
    let parent = path[..path.len() - 1].to_vec();
    let sc = builder.build_scene(&hier_of(design, root, &parent)?).ok()?;
    let id = sc.ids.inst_id(InstId(*path.last()?))?;
    sc.info(id)
}

fn module_db_at(design: &Design, root: usize, path: &NodePath) -> Option<Arc<ModuleDb>> {
    let hier = hier_of(design, root, path)?;
    let key = design.module_chain(&hier).ok()?.last().copied().flatten()?;
    design.module(&key).ok()
}

fn preview(design: &Design, root: usize, path: &NodePath, conv: &ConventionSet) -> PreviewData {
    let Some(db) = module_db_at(design, root, path) else {
        return PreviewData::default();
    };
    let view = build_view(
        &db,
        conv,
        &ViewOptions {
            apply_conventions: true,
            expand_all: false,
        },
    );
    let view = rtlv_heur::collapse_typed_ports(&db, &view);
    let mut d = PreviewData {
        module: db.def_name().to_owned(),
        module_key: db.key().to_hex(),
        ..Default::default()
    };
    for it in &view.items {
        match it {
            rtlv_heur::PortItem::Single(_) => d.unbundled += 1,
            rtlv_heur::PortItem::Bundle(b) => d.bundles.push(PreviewBundle {
                name: b.name.clone(),
                kind: b.kind.clone(),
                key: format!("{}:{}", b.kind, b.name),
                role: match b.role {
                    rtlv_heur::BundleRole::Master => "master",
                    rtlv_heur::BundleRole::Slave => "slave",
                    rtlv_heur::BundleRole::Mixed => "mixed",
                }
                .to_owned(),
                members: b
                    .members
                    .iter()
                    .map(|m| db.string(db.ports[m.idx()].name).to_owned())
                    .collect(),
                incomplete: b.incomplete,
                missing: b.missing.clone(),
                rule: b.origin.rule.clone(),
                priority: b.origin.priority,
            }),
        }
    }
    d
}

/// Suggestions for the ports shown unbundled under `conv`.
pub fn suggestions(
    design: &Design,
    root: usize,
    path: &NodePath,
    conv: &ConventionSet,
) -> SuggestData {
    let Some(db) = module_db_at(design, root, path) else {
        return SuggestData::default();
    };
    let view = build_view(
        &db,
        conv,
        &ViewOptions {
            apply_conventions: true,
            expand_all: false,
        },
    );
    let view = rtlv_heur::collapse_typed_ports(&db, &view);
    let rows = suggest(&db, &view, &SuggestOptions::default())
        .into_iter()
        .map(|s| SuggestRow {
            names: s
                .members
                .iter()
                .filter_map(|p| db.ports.get(p.idx()))
                .map(|p| db.string(p.name).to_owned())
                .collect(),
            suggestion: s,
        })
        .collect();
    SuggestData {
        module: db.def_name().to_owned(),
        rows,
    }
}

fn infer(
    design: &Design,
    module: &ModuleKey,
    names: &[String],
) -> Result<Vec<RuleCandidate>, String> {
    let db = design.module(module).map_err(|e| e.to_string())?;
    let ids = names
        .iter()
        .map(|n| {
            db.ports
                .iter()
                .position(|p| db.string(p.name) == n)
                .map(|i| PortId(i as u32))
                .ok_or_else(|| format!("no port `{n}` in {}", db.def_name()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    infer_rule_for_ports(&db, &ids).map_err(|e| e.to_string())
}

fn flags(design: &Design, root: usize, path: &NodePath) -> Vec<FlagRow> {
    let Some((last, parent)) = path.split_last() else {
        return Vec::new();
    };
    let Some(db) = module_db_at(design, root, &parent.to_vec()) else {
        return Vec::new();
    };
    db.flags_of(InstId(*last))
        .map(|f| FlagRow {
            port: db.string(f.child_port).to_owned(),
            kind: match f.kind {
                ConnFlagKind::ComplexExpr => "complex expression",
                ConnFlagKind::DynamicIndex => "dynamic index",
                ConnFlagKind::InterfaceConnection => "interface connection",
            }
            .to_owned(),
            text: db.string(f.text).to_owned(),
            file: db.string(f.loc.file).to_owned(),
            line: f.loc.line,
        })
        .collect()
}

/// Generate-aware dotted path (`top.u_mid.g[0].u`), unlike `Design::path_string`.
pub fn hier_label(design: &Design, h: &HierPath) -> String {
    let root = design
        .roots()
        .iter()
        .find(|(_, k)| *k == h.root)
        .map(|(n, _)| n.clone())
        .unwrap_or_else(|| h.root.to_hex());
    let mut s = root;
    let mut cur = design.module(&h.root).ok();
    for i in &h.insts {
        let Some(db) = cur.take() else {
            s.push_str(&format!(".#{}", i.0));
            continue;
        };
        let Some(inst) = db.instances.get(i.idx()) else {
            s.push_str(&format!(".#{}", i.0));
            continue;
        };
        let gp = db.string(inst.gen_path);
        s.push('.');
        s.push_str(if gp.is_empty() {
            db.string(inst.name)
        } else {
            gp
        });
        cur = match inst.child {
            ChildRef::Resolved { key, .. } => design.module(&key).ok(),
            ChildRef::Unresolved { .. } => None,
        };
    }
    s
}

/// The statement of `src` that drives its net: the first write recorded for that assign or
/// process, if references were captured.
fn driving_statement(db: &ModuleDb, ix: &ModuleIndex, src: &DriverSource) -> Option<SrcSpan> {
    let owner = match src.kind {
        DriverKind::Assign => RefOwner::Assign(src.target),
        DriverKind::Process => RefOwner::Process(src.target),
        DriverKind::Port | DriverKind::InstanceOutput => return None,
    };
    ix.net_references(src.net)
        .iter()
        .filter_map(|&i| db.references.get(i as usize))
        .filter(|r| r.owner == owner && matches!(r.role, RefRole::Write | RefRole::Opaque))
        .filter(|r| r.lsb.min(r.msb) <= src.msb && src.lsb <= r.lsb.max(r.msb))
        .min_by_key(|r| (r.role != RefRole::Write, r.span.line, r.span.col))
        .map(|r| r.span)
}

/// The row of an endpoint; for an assign / process driver `source` says which net of it.
fn endpoint_row(
    design: &Design,
    ep: &TraceEndpoint,
    role: RowRole,
    source: Option<&DriverSource>,
) -> TraceRow {
    let node: NodePath = ep.hier.insts.iter().map(|i| i.0).collect();
    let base = hier_label(design, &ep.hier);
    let bits = if ep.msb == ep.lsb {
        format!("[{}]", ep.lsb)
    } else {
        format!("[{}:{}]", ep.msb, ep.lsb)
    };
    let chain = design.module_chain(&ep.hier).unwrap_or_default();
    let db = chain
        .last()
        .copied()
        .flatten()
        .and_then(|k| design.module(&k).ok());
    let mut row = TraceRow {
        role,
        label: base.clone(),
        bits,
        file: String::new(),
        line: 0,
        col: 0,
        node,
        select: false,
        direct: false,
        target: RowTarget::None,
    };
    let Some(db) = db else { return row };
    match &ep.kind {
        EndpointKind::Driver { kind, .. } => {
            let what = match kind {
                DriverKind::Assign => "assign",
                DriverKind::Process => "process",
                DriverKind::Port => "port",
                DriverKind::InstanceOutput => "instance output",
            };
            row.label = format!("{base} ({what})");
            let net = source.and_then(|s| Some((s, db.nets.get(s.net.idx())?)));
            if let Some((src, net)) = net {
                row.label = format!("{base}.{} ({what})", db.string(net.name));
                row.target = RowTarget::Net(src.net);
                row.bits = if src.msb == src.lsb {
                    format!("[{}]", src.lsb)
                } else {
                    format!("[{}:{}]", src.msb, src.lsb)
                };
                let statement = design
                    .module_index(&db.key())
                    .ok()
                    .and_then(|ix| driving_statement(&db, &ix, src));
                let (file, line, col) = match statement {
                    Some(s) => (s.file, s.line, s.col),
                    None => (net.loc.file, net.loc.line, net.loc.col),
                };
                row.file = db.string(file).to_owned();
                if row.file.is_empty() {
                    row.file = db.string(db.meta.source_file).to_owned();
                }
                row.line = line;
                row.col = col;
            }
        }
        EndpointKind::RootPort(p) => {
            row.target = RowTarget::Pin(None, *p);
            if let Some(port) = db.ports.get(p.idx()) {
                row.label = format!("{base}.{}", db.string(port.name));
                row.file = db.string(port.loc.file).to_owned();
                row.line = port.loc.line;
                row.col = port.loc.col;
            }
        }
        EndpointKind::InstancePin { inst, port } => {
            let mut ih = ep.hier.clone();
            ih.insts.push(*inst);
            row.node = ih.insts.iter().map(|i| i.0).collect();
            row.select = true;
            row.target = RowTarget::Pin(Some(*inst), *port);
            row.label = hier_label(design, &ih);
            let child = design
                .module_chain(&ih)
                .ok()
                .and_then(|c| c.last().copied().flatten())
                .and_then(|k| design.module(&k).ok());
            if let Some(c) = child
                && let Some(p) = c.ports.get(port.idx())
            {
                row.label = format!("{}.{}", row.label, c.string(p.name));
            }
            if let Some(i) = db.instances.get(inst.idx()) {
                row.file = db.string(i.loc.file).to_owned();
                row.line = i.loc.line;
                row.col = i.loc.col;
            }
        }
        EndpointKind::Unresolved { inst, port_name } => {
            let mut ih = ep.hier.clone();
            ih.insts.push(*inst);
            row.node = ih.insts.iter().map(|i| i.0).collect();
            row.select = true;
            row.label = hier_label(design, &ih);
            if !port_name.is_empty() {
                row.label = format!("{}.{port_name}", row.label);
            }
            if let Some(i) = db.instances.get(inst.idx()) {
                row.file = db.string(i.loc.file).to_owned();
                row.line = i.loc.line;
                row.col = i.loc.col;
            }
        }
    }
    row
}

fn port_net(design: &Design, h: &HierPath, port: rtlv_db::PortId) -> Option<NetId> {
    let key = design.module_chain(h).ok()?.last().copied().flatten()?;
    let db = design.module(&key).ok()?;
    Some(db.ports.get(port.idx())?.net)
}

/// Trace the signal behind scene item `id`: highlight set plus the endpoint list.
pub fn trace_item(design: &Design, sc: &ModuleScene, id: Id) -> Result<TraceResult, String> {
    let child_hier = |inst: Option<InstId>| {
        let mut h = sc.hier.clone();
        h.insts.extend(inst);
        h
    };
    let port_name = |h: &HierPath, port: rtlv_db::PortId| {
        module_db_of(design, h)
            .and_then(|db| {
                db.ports
                    .get(port.idx())
                    .map(|p| db.string(p.name).to_owned())
            })
            .unwrap_or_else(|| format!("#{}", port.0))
    };
    let mut seeds: Vec<(HierPath, NetId)> = Vec::new();
    let mut seed = String::new();
    let mut what = "";
    let merged = sc.merged(id);
    let members = merged
        .as_ref()
        .and_then(|m| {
            module_db_of(design, &sc.hier).map(|db| {
                m.nets
                    .iter()
                    .filter_map(|n| db.nets.get(n.idx()))
                    .map(|n| db.string(n.name).to_owned())
                    .collect()
            })
        })
        .unwrap_or_default();
    match sc.ids.get(id) {
        // a merged wire or connector: every signal it stands for
        _ if merged.is_some() => {
            let m = merged.expect("checked");
            seeds.extend(m.nets.iter().map(|n| (sc.hier.clone(), *n)));
            seed = format!("{} in {}", m.label, hier_label(design, &sc.hier));
            what = "merged wire";
            if m.key.bundle == UNUSED_STUBS {
                seed = format!("unused signals in {}", hier_label(design, &sc.hier));
                what = "unused signals";
            }
        }
        Some(IdTarget::GhostPort { inst, name }) => {
            let nets = sc.reference_seeds(id);
            seeds.extend(nets.into_iter().map(|s| (s.hier, s.net)));
            let h = child_hier(Some(*inst));
            seed = format!("{}.{name}  (unresolved)", hier_label(design, &h));
            what = "unresolved pin";
        }
        Some(IdTarget::Port { inst, port }) => {
            let h = child_hier(*inst);
            seeds.extend(port_net(design, &h, *port).map(|n| (h.clone(), n)));
            seed = format!("{}.{}", hier_label(design, &h), port_name(&h, *port));
            what = "port";
        }
        Some(IdTarget::Bundle {
            inst, members, key, ..
        }) => {
            let h = child_hier(*inst);
            for m in members {
                seeds.extend(port_net(design, &h, *m).map(|n| (h.clone(), n)));
            }
            let (kind, name) = key.split_once(':').unwrap_or(("bundle", key));
            seed = format!(
                "{}.{name}  ({kind}, {} signals)",
                hier_label(design, &h),
                members.len()
            );
            what = "bundle";
        }
        Some(IdTarget::Net { net, .. }) => {
            seeds.push((sc.hier.clone(), *net));
            let name = module_db_of(design, &sc.hier)
                .and_then(|db| db.nets.get(net.idx()).map(|n| db.string(n.name).to_owned()))
                .unwrap_or_else(|| format!("#{}", net.0));
            seed = format!("{}.{name}", hier_label(design, &sc.hier));
            what = "net";
        }
        Some(IdTarget::Edge { .. }) => {
            for (inst, members) in edge_ends(design, sc, id) {
                let h = child_hier(inst);
                for m in members {
                    seeds.extend(port_net(design, &h, m).map(|n| (h.clone(), n)));
                }
            }
            seed = format!("bundled wire in {}", hier_label(design, &sc.hier));
            what = "bundled wire";
        }
        _ => {}
    }
    let mut result = trace_seeds(design, sc, id, seeds, seed, what, members)?;
    result.signals = named_signals(design, sc.reference_seeds(id));
    Ok(result)
}

/// Each seed with the name the member picker shows: the net's, with the instance in front
/// (`u_alu.cin`) where the seeds are not all of one instance.
fn named_signals(design: &Design, seeds: Vec<RefSeed>) -> Vec<(String, RefSeed)> {
    let mixed = seeds.windows(2).any(|w| w[0].hier != w[1].hier);
    seeds
        .into_iter()
        .map(|s| {
            let name = match s.hier.insts.last() {
                Some(_) if mixed => {
                    let at = hier_label(design, &s.hier);
                    format!("{}.{}", at.rsplit('.').next().unwrap_or(&at), s.name)
                }
                _ => s.name.clone(),
            };
            (name, s)
        })
        .collect()
}

/// Trace net `net` of the scene's focus module (it need not be drawn).
pub fn trace_net(design: &Design, sc: &ModuleScene, net: NetId) -> Result<TraceResult, String> {
    let db = module_db_of(design, &sc.hier).ok_or("unresolved module")?;
    let name = db.nets.get(net.idx()).ok_or("no such net")?.name;
    let seed = format!("{}.{}", hier_label(design, &sc.hier), db.string(name));
    let signal = RefSeed {
        hier: sc.hier.clone(),
        net,
        bits: None,
        name: db.string(name).to_owned(),
    };
    let seeds = vec![(sc.hier.clone(), net)];
    let mut result = trace_seeds(design, sc, Id(0), seeds, seed, "net", Vec::new())?;
    result.signals = vec![(signal.name.clone(), signal)];
    Ok(result)
}

fn trace_seeds(
    design: &Design,
    sc: &ModuleScene,
    id: Id,
    seeds: Vec<(HierPath, NetId)>,
    seed: String,
    what: &str,
    members: Vec<String>,
) -> Result<TraceResult, String> {
    let mut nets = BTreeSet::new();
    let wired = wired_nets(design, &seeds);
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for (h, net) in seeds {
        let tr = design.trace(&h, net, None).map_err(|e| e.to_string())?;
        nets.insert((h.insts.iter().map(|i| i.0).collect::<NodePath>(), net.0));
        nets.extend(
            tr.nets
                .iter()
                .map(|n| (n.hier.insts.iter().map(|i| i.0).collect(), n.net.0)),
        );
        // endpoints alone do not say which net an assign or process drives
        let sources = design.driver_sources(&tr).map_err(|e| e.to_string())?;
        for (role, eps) in [
            (RowRole::Driver, &tr.drivers),
            (RowRole::Load, &tr.loads),
            (RowRole::Unresolved, &tr.unresolved),
        ] {
            for ep in eps {
                let mine: Vec<&DriverSource> =
                    sources.iter().filter(|s| s.belongs_to(ep)).collect();
                let on = |s: &DriverSource| wired.contains(&(s.hier.insts.clone(), s.net));
                // the nets of the signal itself, if the statement drives one of them
                let any_on = mine.iter().any(|s| on(s));
                let picked: Vec<Option<&DriverSource>> = if mine.is_empty() {
                    vec![None]
                } else {
                    mine.into_iter()
                        .filter(|s| !any_on || on(s))
                        .map(Some)
                        .collect()
                };
                for source in picked {
                    let mut row = endpoint_row(design, ep, role, source);
                    row.direct = match source {
                        Some(s) => on(s),
                        None => endpoint_on(design, ep, &wired),
                    };
                    let key = (row.label.clone(), row.bits.clone(), row.node.clone());
                    if seen.insert((key, role as u8, row.file.clone(), row.line, row.col)) {
                        rows.push(row);
                    }
                }
            }
        }
    }
    rows.sort_by(|a, b| {
        (!a.direct, a.role as u8, &a.label).cmp(&(!b.direct, b.role as u8, &b.label))
    });
    let wired: Arc<BTreeSet<(NodePath, u32)>> = Arc::new(
        wired
            .iter()
            .map(|(p, n)| (p.iter().map(|i| i.0).collect(), n.0))
            .collect(),
    );
    // a bundled wire whose ends cannot be told apart has no seeds: light what the scene says
    let lit = if wired.is_empty() {
        sc.trace(id).map_err(|e| e.to_string())?.ids().collect()
    } else {
        highlight_in(design, sc, &wired)
    };
    Ok(TraceResult {
        lit,
        rows,
        seed,
        what: what.to_owned(),
        wired,
        nets: Arc::new(nets),
        members,
        signals: Vec::new(),
        member: 0,
        code: None,
    })
}

type Wired = HashSet<(Vec<InstId>, NetId)>;

/// The bundle pills a bundled wire joins. A wire only names the bundle at each end (module and
/// key), so where several pills answer to that, those sharing a signal with the other end win.
pub(crate) fn edge_ends(
    design: &Design,
    sc: &ModuleScene,
    edge: Id,
) -> Vec<(Option<InstId>, Vec<rtlv_db::PortId>)> {
    type End = (Option<InstId>, Vec<rtlv_db::PortId>);
    let keys = sc.expand_keys(edge);
    let candidates: Vec<Vec<(End, Wired)>> = keys
        .iter()
        .map(|k| {
            (1..sc.ids.len() as u32)
                .filter_map(|i| match sc.ids.get(Id(i)) {
                    Some(IdTarget::Bundle {
                        inst,
                        module,
                        key,
                        members,
                    }) if *module == k.module && *key == k.bundle => {
                        let mut h = sc.hier.clone();
                        h.insts.extend(*inst);
                        let seeds: Vec<_> = members
                            .iter()
                            .filter_map(|m| port_net(design, &h, *m).map(|n| (h.clone(), n)))
                            .collect();
                        Some(((*inst, members.clone()), wired_nets(design, &seeds)))
                    }
                    _ => None,
                })
                .collect()
        })
        .collect();
    let mut out: Vec<End> = Vec::new();
    for (n, end) in candidates.iter().enumerate() {
        let joined: Vec<&End> = end
            .iter()
            .filter(|(_, w)| {
                candidates
                    .iter()
                    .enumerate()
                    .filter(|(m, _)| *m != n)
                    .all(|(_, other)| other.iter().any(|(_, o)| !o.is_disjoint(w)))
            })
            .map(|(e, _)| e)
            .collect();
        // only an unambiguous end is trusted
        if joined.len() == 1 && !out.contains(joined[0]) {
            out.push(joined[0].clone());
        }
    }
    out
}

/// The nets that are the same signal as one of `seeds`: connected through ports and wires,
/// never through logic. (The db trace also follows logic downstream; this tells the two apart.)
/// Whole nets are followed: a net reached by going down the hierarchy is not followed back up,
/// so that concatenations do not drag in their other parts.
fn wired_nets(design: &Design, seeds: &[(HierPath, NetId)]) -> Wired {
    let mut out = Wired::new();
    let mut work: Vec<(HierPath, NetId, bool)> =
        seeds.iter().map(|(h, n)| (h.clone(), *n, true)).collect();
    while let Some((h, net, may_ascend)) = work.pop() {
        if !out.insert((h.insts.clone(), net)) {
            continue;
        }
        let Some(key) = design
            .module_chain(&h)
            .ok()
            .and_then(|c| c.last().copied().flatten())
        else {
            continue;
        };
        let (Ok(db), Ok(ix)) = (design.module(&key), design.module_index(&key)) else {
            continue;
        };
        for nc in ix.net_connections(net) {
            let Some(c) = db.connections.get(nc.conn as usize) else {
                continue;
            };
            let mut ch = h.clone();
            ch.insts.push(c.inst);
            if let Some(cdb) = module_db_of(design, &ch)
                && let Some(p) = cdb.ports.get(c.child_port.idx())
            {
                work.push((ch, p.net, false));
            }
        }
        let mut up = h.clone();
        let Some(inst) = up.insts.pop() else { continue };
        if !may_ascend {
            continue;
        }
        let Some(pkey) = design
            .module_chain(&up)
            .ok()
            .and_then(|c| c.last().copied().flatten())
        else {
            continue;
        };
        let (Ok(pdb), Ok(pix)) = (design.module(&pkey), design.module_index(&pkey)) else {
            continue;
        };
        for &p in ix.net_ports(net) {
            for &ci in pix.inst_connections(inst) {
                let Some(c) = pdb.connections.get(ci as usize) else {
                    continue;
                };
                if c.child_port != p {
                    continue;
                }
                let r = c.slice_start as usize..(c.slice_start + c.slice_len) as usize;
                for s in pdb.conn_slices.get(r).unwrap_or_default() {
                    work.push((up.clone(), s.net, true));
                }
            }
        }
    }
    out
}

fn endpoint_on(design: &Design, ep: &TraceEndpoint, wired: &Wired) -> bool {
    let Some(db) = module_db_of(design, &ep.hier) else {
        return false;
    };
    let here = |n: NetId| wired.contains(&(ep.hier.insts.clone(), n));
    match &ep.kind {
        EndpointKind::Driver { kind, target } => db
            .drivers
            .iter()
            .any(|d| d.kind == *kind && d.target == *target && here(d.net)),
        EndpointKind::RootPort(p) => db.ports.get(p.idx()).is_some_and(|p| here(p.net)),
        EndpointKind::InstancePin { inst, port } => {
            let mut ch = ep.hier.clone();
            ch.insts.push(*inst);
            module_db_of(design, &ch)
                .and_then(|c| c.ports.get(port.idx()).map(|p| p.net))
                .is_some_and(|n| wired.contains(&(ch.insts.clone(), n)))
        }
        EndpointKind::Unresolved { inst, port_name } => db
            .unresolved_conns
            .iter()
            .filter(|c| c.inst == *inst && db.string(c.port_name) == port_name)
            .any(|c| {
                let r = c.slice_start as usize..(c.slice_start + c.slice_len) as usize;
                db.conn_slices
                    .get(r)
                    .unwrap_or_default()
                    .iter()
                    .any(|s| here(s.net))
            }),
    }
}

fn module_db_of(design: &Design, h: &HierPath) -> Option<Arc<ModuleDb>> {
    let key = design.module_chain(h).ok()?.last().copied().flatten()?;
    design.module(&key).ok()
}

/// Scene items of `sc` that lie on the traced signal given by `nets`: wires and boundary ports
/// of the focus module, the child pins and boxes the signal enters, and collapsed bundles with a
/// member on it.
pub fn highlight_in(
    design: &Design,
    sc: &ModuleScene,
    nets: &BTreeSet<(NodePath, u32)>,
) -> HashSet<Id> {
    let mut out = HashSet::new();
    let focus: NodePath = sc.hier.insts.iter().map(|i| i.0).collect();
    let Some(db) = module_db_of(design, &sc.hier) else {
        return out;
    };
    let within = |path: &NodePath| {
        nets.range((path.clone(), 0)..)
            .take_while(|(p, _)| p == path)
            .map(|(_, n)| NetId(*n))
            .collect::<Vec<_>>()
    };
    // (instance, port) pins on the signal
    let mut pins: HashSet<(Option<InstId>, u32)> = HashSet::new();
    let mine: HashSet<NetId> = within(&focus).into_iter().collect();
    for n in &mine {
        out.extend(sc.ids.net_ids(*n).iter().copied());
    }
    for (i, p) in db.ports.iter().enumerate() {
        if mine.contains(&p.net) {
            pins.insert((None, i as u32));
        }
    }
    for i in 0..db.instances.len() as u32 {
        let mut child = focus.clone();
        child.push(i);
        // anything at or below this instance
        if !nets
            .range((child.clone(), 0)..)
            .next()
            .is_some_and(|(p, _)| p.starts_with(&child))
        {
            continue;
        }
        out.extend(sc.ids.inst_id(InstId(i)));
        let below: HashSet<NetId> = within(&child).into_iter().collect();
        if below.is_empty() {
            continue;
        }
        let mut h = sc.hier.clone();
        h.insts.push(InstId(i));
        if let Some(c) = module_db_of(design, &h) {
            for (k, p) in c.ports.iter().enumerate() {
                if below.contains(&p.net) {
                    pins.insert((Some(InstId(i)), k as u32));
                }
            }
        }
    }
    for (inst, port) in &pins {
        out.extend(sc.ids.port_id(*inst, rtlv_db::PortId(*port)));
    }
    let mut pills = Vec::new();
    for k in 1..sc.ids.len() as u32 {
        if let Some(IdTarget::Bundle {
            inst,
            module,
            key,
            members,
        }) = sc.ids.get(Id(k))
            && members.iter().any(|m| pins.contains(&(*inst, m.0)))
        {
            out.insert(Id(k));
            pills.push((*module, key.as_str()));
        }
    }
    // a bundled wire is on the signal when the pills at all of its bundle ends are
    for k in 1..sc.ids.len() as u32 {
        if matches!(sc.ids.get(Id(k)), Some(IdTarget::Edge { .. })) {
            let ends = sc.expand_keys(Id(k));
            if !ends.is_empty()
                && ends
                    .iter()
                    .all(|e| pills.contains(&(e.module, e.bundle.as_str())))
            {
                out.insert(Id(k));
            }
        }
    }
    out
}

/// The scene item standing for `target` in `sc`: the pin itself, the collapsed bundle holding
/// it, or the wire / boundary port of a net.
pub fn row_item(design: &Design, sc: &ModuleScene, target: RowTarget) -> Option<Id> {
    let pin = |inst: Option<InstId>, port: rtlv_db::PortId| {
        sc.ids.port_id(inst, port).or_else(|| {
            (1..sc.ids.len() as u32).map(Id).find(|id| {
                matches!(sc.ids.get(*id), Some(IdTarget::Bundle { inst: i, members, .. })
                    if *i == inst && members.contains(&port))
            })
        })
    };
    match target {
        RowTarget::None => None,
        RowTarget::Pin(inst, port) => pin(inst, port),
        RowTarget::Net(net) => {
            let db = module_db_of(design, &sc.hier)?;
            let boundary = db.ports.iter().position(|p| p.net == net);
            boundary
                .and_then(|p| pin(None, rtlv_db::PortId(p as u32)))
                .or_else(|| sc.ids.net_ids(net).first().copied())
        }
    }
}

fn worker(
    design: Arc<Design>,
    root: usize,
    conv: ConventionSet,
    rx: Receiver<Req>,
    tx: Sender<Resp>,
    repaint: Option<egui::Context>,
    hinting: Arc<Mutex<Hinting>>,
) {
    let mut conv = conv;
    let mut builder = SceneBuilder::new(design.clone(), conv.clone(), SceneOptions::default());
    let mut sources = SourceContext::default();
    let mut files = SourceCache::default();
    // modules whose scene was built (their children are loaded)
    let mut drawn: HashSet<NodePath> = HashSet::new();
    // fill in the code of the member the panel is to show
    let with_code =
        |t: &mut TraceResult, member: usize, ctx: &SourceContext, c: &mut SourceCache| {
            t.member = member.min(t.signals.len().saturating_sub(1));
            t.code = t
                .signals
                .get(t.member)
                .map(|s| Arc::new(code::collect(&design, &s.1, ctx, c)));
        };
    for req in rx {
        let resp = match req {
            Req::Children(p) => {
                let r = children(&builder, &conv, root, &p, drawn.contains(&p));
                Resp::Children(p, r)
            }
            Req::Scene(p) => {
                let r = hier_of(&design, root, &p)
                    .ok_or_else(|| "no such root".to_owned())
                    .and_then(|h| builder.build_scene(&h).map_err(|e| e.to_string()))
                    .map(Arc::new);
                if let Ok(sc) = &r {
                    drawn.insert(p.clone());
                    let def = sc.def_name();
                    let mut h = hinting.lock().unwrap();
                    h.all.insert(def.to_owned(), sc.layout_hint());
                    if builder.hint(def).is_some() {
                        h.set.insert(def.to_owned());
                    } else {
                        h.set.remove(def);
                    }
                }
                Resp::Scene(p, r)
            }
            Req::Info(p) => {
                let i = info(&builder, root, &p).map(Box::new);
                // the info of an instance draws its parent
                if let Some((_, parent)) = p.split_last()
                    && i.is_some()
                {
                    drawn.insert(parent.to_vec());
                }
                let f = flags(&design, root, &p);
                Resp::Info(p, i, f)
            }
            Req::Preview(p, cand) => {
                let d = preview(&design, root, &p, &cand);
                Resp::Preview(p, cand.fingerprint(), d)
            }
            Req::Bundles(p) => {
                let d = preview(&design, root, &p, &conv);
                Resp::Bundles(p, d)
            }
            Req::Trace(p, sc, id) => match trace_item(&design, &sc, id) {
                Ok(mut t) => {
                    with_code(&mut t, 0, &sources, &mut files);
                    Resp::Trace(p, id, Box::new(t))
                }
                Err(e) => {
                    eprintln!("rtlv: trace failed: {e}");
                    Resp::Trace(p, id, Box::default())
                }
            },
            Req::TraceNet(p, sc, net, id) => {
                let mut t = trace_net(&design, &sc, net).unwrap_or_else(|e| {
                    eprintln!("rtlv: trace failed: {e}");
                    TraceResult::default()
                });
                with_code(&mut t, 0, &sources, &mut files);
                Resp::Trace(p, id, Box::new(t))
            }
            Req::Retrace(p, seed, picked) => {
                let mut r = retrace(&builder, root, p, &seed).map(Box::new);
                if let Some(r) = &mut r {
                    let member = picked
                        .and_then(|n| r.result.signals.iter().position(|s| s.0 == n))
                        .unwrap_or(0);
                    with_code(&mut r.result, member, &sources, &mut files);
                }
                Resp::Retraced(r)
            }
            Req::Code(member, seed) => {
                let data = Arc::new(code::collect(&design, &seed, &sources, &mut files));
                Resp::Code(member, seed, data)
            }
            Req::Sources(c) => {
                sources = c;
                continue;
            }
            Req::Markers(on) => {
                let mut o = builder.options();
                o.markers = on;
                builder.set_options(o);
                continue;
            }
            Req::Hints(h) => {
                builder.set_hints(h);
                continue;
            }
            Req::ForgetHint(def) => {
                builder.clear_hint(&def);
                continue;
            }
            Req::Issues(p) => {
                let r = hier_of(&design, root, &p)
                    .ok_or_else(|| "no such root".to_owned())
                    .and_then(|h| builder.module_issues(&h).map_err(|e| e.to_string()))
                    .map(Arc::new);
                Resp::Issues(p, r)
            }
            Req::DesignIssues => Resp::DesignIssues(
                builder
                    .design_issues()
                    .map(Arc::new)
                    .map_err(|e| e.to_string()),
            ),
            Req::Highlight(sc, nets) => {
                let ids = highlight_in(&design, &sc, &nets);
                Resp::Highlight(sc, ids)
            }
            Req::Conventions(c) => {
                conv = c;
                let (hints, arrangement) = (builder.hints(), builder.arrangement());
                let open = builder.expanded_groups();
                builder = SceneBuilder::new(design.clone(), conv.clone(), builder.options());
                builder.set_arrangement(arrangement);
                builder.set_hints(hints);
                builder.set_expanded_groups(open);
                continue;
            }
            Req::Arrangement(a) => {
                builder.set_arrangement(a);
                continue;
            }
            Req::Changes { root, path, old } => {
                let u = update(&builder, &old, root, &path).map(Box::new);
                Resp::Changes(root, path, u)
            }
            Req::Suggest(p) => {
                let d = suggestions(&design, root, &p, &conv);
                Resp::Suggest(p, d)
            }
            Req::Infer { seq, module, ports } => {
                Resp::Inferred(seq, infer(&design, &module, &ports))
            }
            Req::Expanded(set) => {
                let mut o = builder.options();
                if o.expanded != set {
                    // keep what is drawn where it is
                    let hints = builder.hints();
                    hinting.lock().unwrap().set.extend(hints.keys().cloned());
                    builder.set_hints(hints);
                    o.expanded = set;
                    builder.set_options(o);
                }
                continue;
            }
            Req::Search(q) => {
                let hits = builder.search(&q, 50);
                Resp::Search(q, hits.iter().map(hit_entry).collect())
            }
            Req::Options { raw, show_globals } => {
                builder.set_options(options_with(builder.options(), raw, show_globals));
                continue;
            }
            Req::Groups(open) => {
                builder.set_expanded_groups(open);
                continue;
            }
        };
        if tx.send(resp).is_err() {
            break;
        }
        if let Some(c) = &repaint {
            c.request_repaint();
        }
    }
}

impl Service {
    pub fn spawn(
        design: Arc<Design>,
        root: usize,
        conv: ConventionSet,
        repaint: Option<egui::Context>,
    ) -> Service {
        let (rtx, rrx) = channel();
        let (stx, srx) = channel();
        let d = design.clone();
        let hinting: Arc<Mutex<Hinting>> = Arc::default();
        let h = hinting.clone();
        let handle = std::thread::spawn(move || worker(d, root, conv, rrx, stx, repaint, h));
        Service {
            tx: Some(rtx),
            rx: srx,
            pending: 0,
            handle: Some(handle),
            design,
            hinting,
        }
    }

    /// Layout orders of what this worker has shown, to be carried to its successor.
    pub fn hints(&self) -> LayoutHints {
        self.hinting.lock().unwrap().all.clone()
    }

    /// Take over the orders of an earlier worker (before the first scene is asked for).
    pub fn set_hints(&mut self, hints: LayoutHints) {
        {
            let mut h = self.hinting.lock().unwrap();
            h.set.extend(hints.keys().cloned());
            h.all.extend(hints.clone());
        }
        self.send(Req::Hints(hints));
    }

    /// Is the module definition `def` laid out under a hint?
    pub fn has_hint(&self, def: &str) -> bool {
        self.hinting.lock().unwrap().set.contains(def)
    }

    /// Drop the hint of `def`: its next scene is the plain automatic layout.
    pub fn forget_hint(&mut self, def: &str) {
        {
            let mut h = self.hinting.lock().unwrap();
            h.set.remove(def);
            h.all.remove(def);
        }
        self.send(Req::ForgetHint(def.to_owned()));
    }

    pub fn design(&self) -> &Arc<Design> {
        &self.design
    }

    pub fn send(&mut self, req: Req) {
        if !matches!(
            req,
            Req::Options { .. }
                | Req::Groups(_)
                | Req::Conventions(_)
                | Req::Expanded(_)
                | Req::Arrangement(_)
                | Req::Sources(_)
                | Req::Markers(_)
                | Req::Hints(_)
                | Req::ForgetHint(_)
        ) {
            self.pending += 1;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(req);
        }
    }

    /// Non-blocking: everything that arrived so far.
    pub fn poll(&mut self) -> Vec<Resp> {
        let v: Vec<Resp> = self.rx.try_iter().collect();
        self.pending = self.pending.saturating_sub(v.len());
        v
    }

    pub fn is_idle(&self) -> bool {
        self.pending == 0
    }

    /// Block (tests only) until all outstanding requests answered or `timeout` elapsed.
    pub fn wait(&mut self, timeout: Duration) -> Vec<Resp> {
        let end = Instant::now() + timeout;
        let mut out = Vec::new();
        while self.pending > 0 {
            let left = end.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(r) => {
                    self.pending -= 1;
                    out.push(r);
                }
                Err(_) => break,
            }
        }
        out
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
