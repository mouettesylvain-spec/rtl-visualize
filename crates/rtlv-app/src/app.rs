//! The egui application: panels around a [`CanvasBackend`], driven by the pure [`AppState`].
//! Each panel lives in its own submodule.

mod arrange;
mod conventions;
mod follow;
mod groups;
mod issues;
mod live;
mod open;
mod panels;
mod search;
mod select;
mod suggest;
mod testbench;
mod trace;
mod window;

pub use conventions::{ConvTab, FormConflict, conventions_viewport, match_lines};
pub use follow::{ChipInfo, QUIET as FOLLOW_QUIET};
pub use issues::{counts as issue_counts, issue_label};
pub use live::{LiveInfo, Swapped};
pub use select::BundleDialog;
pub use suggest::SuggestionRef;
pub use trace::{entry_label, row_label, show_label};
pub use window::resize_zone;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Key, Modifiers};
use rtlv_db::{ChildRef, Design, InstId, ModuleKey, NetId};
use rtlv_heur::ConventionSet;
use rtlv_render::{Id, Theme, ThemeTransition};
use rtlv_scene::{DesignIssues, ExpandKey, IdTarget, Issue, ModuleIssues, ModuleScene, NodeInfo};

use crate::canvas::{CanvasBackend, CanvasCmd, CanvasEvent, Target, ViewInfo};
use crate::cli::project_dir;
use crate::code::{CodeData, Jump, SourceContext};
use crate::editor::{
    Editor, EditorAction, FILE_NAME, Layer, RuleDraft, default_user_path, split_list,
};
use crate::launch::EditorKind;
use crate::pipeline::{
    BuildMsg, ChildRow, FlagRow, PreviewData, Req, Resp, RowTarget, Service, Source, SuggestData,
    TraceResult, row_item, spawn_build,
};
use crate::state::{Action, AppState, BuildState, Effect, NodePath, Session};
use crate::theme::{apply_style, install_fonts, render_theme};

#[derive(Default)]
struct Cache {
    children: HashMap<NodePath, Result<Vec<ChildRow>, String>>,
    requested_children: HashSet<NodePath>,
    info: HashMap<NodePath, Option<Box<NodeInfo>>>,
    requested_info: HashSet<NodePath>,
    flags: HashMap<NodePath, Vec<FlagRow>>,
    bundles: HashMap<NodePath, PreviewData>,
    requested_bundles: HashSet<NodePath>,
    scene: Option<(NodePath, Arc<ModuleScene>)>,
    /// A new scene held back until its trace highlight is computed (the old one stays up).
    next_scene: Option<(NodePath, Arc<ModuleScene>)>,
    suggestions: HashMap<NodePath, SuggestData>,
    requested_suggestions: HashSet<NodePath>,
    issues: HashMap<NodePath, Result<Arc<ModuleIssues>, String>>,
    requested_issues: HashSet<NodePath>,
    design_issues: Option<Result<Arc<DesignIssues>, String>>,
    requested_design_issues: bool,
}

impl Cache {
    /// Everything derived from the conventions or scene options is stale: ask again when
    /// needed, and keep showing the old answers until the new ones arrive.
    fn refresh(&mut self) {
        self.requested_info.clear();
        self.requested_bundles.clear();
        self.requested_suggestions.clear();
    }
}

/// The bundles and merges the signal panel offers to expand or collapse for item `id`.
fn panel_expand(sc: &ModuleScene, id: Id) -> Vec<ExpandKey> {
    let mut keys = sc.expand_keys(id);
    // an item of an expanded merge can merge it again
    keys.extend(sc.expanded_merge(id).filter(|k| !keys.contains(k)));
    keys
}

/// A node path as part of a text key.
fn path_key(p: &NodePath) -> String {
    p.iter().map(u32::to_string).collect::<Vec<_>>().join("/")
}

/// A command of the arrangement / selection / suggestion features, issued while drawing.
enum Cmd {
    UndoLayout,
    ResetLayout,
    SelectionTarget(Option<u32>),
    OpenBundle,
    ClearSelection,
    Candidate(usize),
    SaveBundle(Layer),
    CloseBundle,
    PreviewSuggestion(SuggestionRef),
    AcceptSuggestion(SuggestionRef, Layer),
    DismissSuggestion(String),
    /// Unfold / fold a long value of the info panel.
    ToggleText(String),
    /// Open a source location (file as stored, line, column; column 0 = unknown).
    OpenSource(String, u32, u32),
    ChooseEditor(EditorKind),
    Live(live::LiveAction),
    /// Show the code of this member of the traced item.
    Member(usize),
    /// Go to this entry of the code list on the canvas.
    CodeEntry(usize),
    ShowIssues(bool),
    IssueScope(bool),
    Issue(Arc<Issue>),
    ClearIssue,
    /// The testbench view's panels.
    Tb(testbench::TbCmd),
    /// Instance groups (ADR-0015).
    Group(groups::GroupCmd),
}

/// Form state of the rule editor (strings as typed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleForm {
    /// Layer the rule will be saved to.
    pub layer: Layer,
    /// Layer and name of the rule being edited (`None` = new rule). Saving to another layer
    /// adds a copy there; the edited rule is only replaced in its own layer.
    pub editing: Option<(Layer, String)>,
    pub name: String,
    pub pattern: String,
    pub group_by: String,
    pub min_members: usize,
    pub required: String,
    pub master: String,
    pub slave: String,
    pub color: String,
}

impl Default for RuleForm {
    fn default() -> Self {
        RuleForm {
            layer: Layer::User,
            editing: None,
            name: String::new(),
            pattern: String::new(),
            group_by: String::new(),
            min_members: 2,
            required: String::new(),
            master: String::new(),
            slave: String::new(),
            color: String::new(),
        }
    }
}

impl RuleForm {
    pub fn draft(&self) -> RuleDraft {
        RuleDraft {
            name: self.name.trim().to_owned(),
            pattern: self.pattern.clone(),
            group_by: self.group_by.trim().to_owned(),
            min_members: self.min_members,
            required: split_list(&self.required),
            master: split_list(&self.master),
            slave: split_list(&self.slave),
            color: self.color.trim().to_owned(),
        }
    }
    /// The form for editing the rule of `layer` named like `d`.
    pub fn edit(layer: Layer, d: &RuleDraft) -> RuleForm {
        RuleForm {
            layer,
            editing: Some((layer, d.name.clone())),
            name: d.name.clone(),
            pattern: d.pattern.clone(),
            group_by: d.group_by.clone(),
            min_members: d.min_members,
            required: d.required.join(", "),
            master: d.master.join(", "),
            slave: d.slave.join(", "),
            color: d.color.clone(),
        }
    }
    /// Index of the rule that saving the form replaces (`None`: saving adds a rule).
    fn replaces(&self, editor: &Editor) -> Option<usize> {
        let (layer, name) = self.editing.as_ref()?;
        (*layer == self.layer)
            .then(|| editor.index_of(*layer, name))
            .flatten()
    }
    fn is_blank(&self) -> bool {
        self.name.trim().is_empty() && self.pattern.is_empty()
    }
}

/// Matched bundles of the selected module under the (draft) conventions.
#[derive(Clone, Debug)]
pub struct PreviewState {
    pub path: NodePath,
    pub fingerprint: [u8; 32],
    pub data: PreviewData,
}

/// The active signal trace. It survives navigation and re-layouts until it is closed or
/// replaced by a new trace.
#[derive(Clone)]
pub struct TraceView {
    /// Focus module the clicked scene belongs to.
    pub path: NodePath,
    pub id: Id,
    pub result: Option<TraceResult>,
    /// Index in `result.rows` of the row last clicked.
    pub selected: Option<usize>,
    /// Scene the click happened in.
    origin: Arc<ModuleScene>,
    /// Bundles the clicked item stands for (expand buttons).
    pub expand: Vec<ExpandKey>,
    /// Also light what the signal feeds through assigns and logic (off: its own wires only).
    pub downstream: bool,
    /// The net of `path` a search hit asked for (its wire stays marked as selected).
    net: Option<NetId>,
    /// Which of `result.signals` the code panel is to show.
    pub member: usize,
    /// Where the code entry last followed leads.
    jump: Option<Jump>,
}

impl TraceView {
    /// Name of the member whose code is wanted.
    fn member_name(&self) -> Option<String> {
        Some(self.result.as_ref()?.signals.get(self.member)?.0.clone())
    }

    /// The nets the canvas lights.
    pub fn shown_nets(&self) -> Option<Arc<BTreeSet<(NodePath, u32)>>> {
        let r = self.result.as_ref()?;
        Some(if self.downstream {
            r.nets.clone()
        } else {
            r.wired.clone()
        })
    }
}

/// Actions and data requests collected while drawing (applied after the frame's panels).
#[derive(Default)]
struct Out {
    actions: Vec<Action>,
    want_children: Vec<NodePath>,
    expand_all: bool,
    open_conventions: bool,
    close_trace: bool,
    trace_row: Option<usize>,
    trace_downstream: Option<bool>,
    canvas: Vec<CanvasCmd>,
    toggle_fullscreen: bool,
    cmds: Vec<Cmd>,
    hovered_suggestion: Option<SuggestionRef>,
}

pub struct App {
    pub state: AppState,
    canvas: crate::canvas::Gated,
    service: Option<Service>,
    build_rx: Option<Receiver<BuildMsg>>,
    cache: Cache,
    root_names: Vec<String>,
    session_path: Option<PathBuf>,
    pending_fly: Option<NodePath>,
    /// A net found by search, to be traced once its module is shown.
    pending_net: Option<(NodePath, u32)>,
    /// "Open in editor" settings and running launches.
    open: open::Opener,
    /// Rule whose deletion awaits confirmation.
    confirm_delete: Option<(Layer, String)>,
    /// State of the conventions window.
    conv: conventions::ConvWindow,
    /// Chrome and canvas colours (cross-fades on theme changes).
    colors: Option<(bool, ThemeTransition)>,
    pub(crate) theme: Theme,
    fonts_installed: bool,
    /// Draw the window frame (title bar behaviour, buttons, resize edges) ourselves.
    pub custom_frame: bool,
    /// Last text handed to the clipboard (for tests / status line).
    pub last_copied: Option<String>,
    pub build_summary: Option<String>,
    ctx: Option<egui::Context>,
    pub editor: Editor,
    pub editor_open: bool,
    pub form: RuleForm,
    form_candidate: Option<Result<ConventionSet, String>>,
    form_seen: Option<RuleForm>,
    pub import_text: String,
    /// The last convention error came from the import box (it is shown there).
    import_failed: bool,
    pub preview: Option<PreviewState>,
    preview_req: Option<(NodePath, [u8; 32])>,
    pub trace: Option<TraceView>,
    use_convention_files: bool,
    layout: arrange::Layouts,
    picked: select::Selection,
    pub dialog: Option<BundleDialog>,
    infer_seq: u64,
    previews: suggest::Previews,
    /// Marked items last handed to the canvas (`None`: it has forgotten them).
    marked: Option<HashSet<Id>>,
    /// Long values unfolded in the info panel.
    expanded_text: HashSet<String>,
    /// Last problem or confirmation, shown in the status bar.
    pub notice: Option<String>,
    /// Rectangle of the info panel in the last frame.
    pub info_rect: Option<egui::Rect>,
    /// Update on save, for source builds.
    live: Option<Box<live::Live>>,
    /// "Update on save" is switched off.
    watch_off: bool,
    slang_path: Option<PathBuf>,
    /// The conventions last handed to the scene worker.
    conventions: Option<ConventionSet>,
    /// Counts changes of what the scene worker was told (conventions, options, arrangement).
    view_epoch: u64,
    /// Where live sessions listen for editor notifications.
    notify_dir: Option<PathBuf>,
    /// The user's latest input.
    last_input: Option<Instant>,
    /// How long after it an update leaves the camera alone.
    quiet: Duration,
    /// Items marked as new in the current view.
    fresh: HashSet<Id>,
    /// Where the sources of the design on screen are and how they were when it was built.
    sources: SourceContext,
    issues: issues::IssueView,
    /// A code entry whose item is to be framed once its module is shown.
    pending_jump: Option<Jump>,
    /// The testbench view (ADR-0013).
    tb: testbench::Tb,
    /// Instance groups: selection, tree nodes, context menu (ADR-0015).
    group_ui: groups::GroupUi,
}

impl App {
    pub fn new(
        canvas: Box<dyn CanvasBackend>,
        session: Session,
        session_path: Option<PathBuf>,
    ) -> App {
        App {
            state: AppState::new(session),
            canvas: crate::canvas::Gated::new(canvas),
            service: None,
            build_rx: None,
            cache: Cache::default(),
            root_names: Vec::new(),
            session_path,
            pending_fly: None,
            pending_net: None,
            open: Default::default(),
            confirm_delete: None,
            conv: Default::default(),
            colors: None,
            theme: Theme::dark(),
            fonts_installed: false,
            custom_frame: false,
            last_copied: None,
            build_summary: None,
            ctx: None,
            editor: Editor::default(),
            editor_open: false,
            form: RuleForm::default(),
            form_candidate: None,
            form_seen: None,
            import_text: String::new(),
            import_failed: false,
            preview: None,
            preview_req: None,
            trace: None,
            use_convention_files: false,
            layout: Default::default(),
            picked: Default::default(),
            dialog: None,
            infer_seq: 0,
            previews: Default::default(),
            marked: None,
            expanded_text: HashSet::new(),
            notice: None,
            info_rect: None,
            live: None,
            watch_off: false,
            slang_path: None,
            conventions: None,
            view_epoch: 0,
            notify_dir: None,
            last_input: None,
            quiet: follow::QUIET,
            fresh: HashSet::new(),
            sources: SourceContext::default(),
            issues: Default::default(),
            pending_jump: None,
            tb: Default::default(),
            group_ui: Default::default(),
        }
    }

    /// Persist the convention layers: user file in the config dir, workspace file next to the
    /// design (`<design>/rtlv-conventions.toml`, set when the design is opened).
    pub fn enable_convention_files(&mut self) {
        self.enable_convention_files_with(default_user_path());
    }

    /// [`App::enable_convention_files`] with an explicit user file.
    pub fn enable_convention_files_with(&mut self, user: Option<PathBuf>) {
        self.use_convention_files = true;
        let ws = self.editor.workspace_path.clone();
        self.editor = Editor::new(user, ws);
        self.report_broken_layers();
    }

    /// Say so when a conventions file cannot be read.
    fn report_broken_layers(&mut self) {
        let broken = [Layer::User, Layer::Workspace]
            .into_iter()
            .find_map(|l| self.editor.read_only(l));
        if let Some(why) = broken {
            self.notice = Some(why.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }

    /// Project directory of a source (unless overridden): layout file and workspace
    /// conventions.
    fn use_source(&mut self, source: &Source) {
        let project = self
            .layout
            .project_override
            .clone()
            .unwrap_or_else(|| project_dir(source));
        if self.use_convention_files {
            // where the workspace file lived before there were project directories
            let old = match source {
                Source::Design(_) => project_dir(source),
                Source::Sv { cache, .. } => cache.clone(),
            }
            .join(FILE_NAME);
            let new = project.join(FILE_NAME);
            self.editor.workspace_fallback = (old != new).then_some(old);
            self.editor.workspace_path = Some(new);
            self.editor.reload();
            self.report_broken_layers();
        }
        self.set_project_dir(Some(project));
    }

    /// Use explicit layer files (tests). Reloads the layers and re-applies.
    pub fn set_convention_files(&mut self, user: Option<PathBuf>, workspace: Option<PathBuf>) {
        self.editor = Editor::new(user, workspace);
        self.push_conventions();
    }

    /// Open the conventions window / close it.
    pub fn set_editor_open(&mut self, open: bool) {
        if open && !self.editor_open {
            // look at the files at once
            self.poll_conventions();
        }
        self.editor_open = open;
    }

    /// Apply a convention editor change. On success the scene builder is rebuilt with the new
    /// `ConventionSet` (its fingerprint is part of every layout cache key).
    pub fn editor_action(&mut self, a: EditorAction) -> Result<bool, String> {
        let before = self.editor.effective().fingerprint();
        let r = self.editor.apply(a);
        if matches!(r, Ok(true)) || self.rules_loaded_since(before) {
            self.push_conventions();
        }
        self.sync_form();
        r
    }

    /// Did a refused change load other rules from disk? (Not those of a file that cannot be
    /// read: the view keeps what it has.)
    fn rules_loaded_since(&self, before: [u8; 32]) -> bool {
        [Layer::User, Layer::Workspace]
            .into_iter()
            .all(|l| self.editor.read_only(l).is_none())
            && self.editor.effective().fingerprint() != before
    }

    fn push_conventions(&mut self) {
        let conv = self.editor.effective();
        self.conventions = Some(conv.clone());
        self.view_epoch += 1;
        self.send(Req::Conventions(conv));
        self.cache.refresh();
        self.preview_req = None;
        self.form_seen = None;
        if self.service.is_some() && self.cache.scene.is_some() {
            let f = self.state.focus().clone();
            self.send(Req::Scene(f));
        }
        // auto groups follow `[instance_groups]`
        self.refresh_children();
    }

    /// End the signal trace (close button, Esc, or another design).
    pub fn close_trace(&mut self) {
        if self.trace.take().is_some() {
            self.canvas.set_highlight(HashSet::new());
            self.sync_canvas_selection();
        }
    }

    /// Switch the canvas highlight between the signal's own wires and its downstream cone.
    pub fn set_trace_downstream(&mut self, on: bool) {
        let Some(t) = self.trace.as_mut() else { return };
        t.downstream = on;
        let Some(nets) = t.shown_nets() else { return };
        let scenes: Vec<_> = [&self.cache.next_scene, &self.cache.scene]
            .into_iter()
            .flatten()
            .map(|(_, sc)| sc.clone())
            .collect();
        for sc in scenes {
            self.send(Req::Highlight(sc, nets.clone()));
        }
    }

    /// Scene item of the trace row or code entry last followed, while the view is still where
    /// it led.
    fn trace_row_item(&self) -> Option<Id> {
        let t = self.trace.as_ref()?;
        let (node, select, target) = match &t.jump {
            Some(j) => (&j.node, j.select, j.target),
            None => {
                let row = t.result.as_ref()?.rows.get(t.selected?)?;
                (&row.node, row.select, row.target)
            }
        };
        let (fp, sc) = self.cache.scene.as_ref()?;
        let there = if select {
            self.state.selection() == Some(node)
                && node.split_last().is_some_and(|(_, p)| p == &fp[..])
        } else {
            self.state.selection().is_none() && fp == node
        };
        if !there {
            return None;
        }
        row_item(self.design()?, sc, target)
    }

    /// The uses of the signal the panel shows, once read.
    pub fn code(&self) -> Option<&CodeData> {
        self.trace.as_ref()?.result.as_ref()?.code.as_deref()
    }

    /// Show the code of member `i` of the traced bundle or merged wire.
    pub fn pick_member(&mut self, i: usize) {
        let Some(t) = self.trace.as_mut() else { return };
        let Some(seed) = t.result.as_ref().and_then(|r| r.signals.get(i)) else {
            return;
        };
        let seed = seed.1.clone();
        t.member = i;
        t.jump = None;
        self.send(Req::Code(i, seed));
    }

    /// Read the shown code again (files may have been saved since).
    pub fn refresh_code(&mut self) {
        let seed = self.trace.as_ref().and_then(|t| {
            let s = t.result.as_ref()?.signals.get(t.member)?;
            Some((t.member, s.1.clone()))
        });
        if let Some((i, s)) = seed {
            self.send(Req::Code(i, s));
        }
    }

    /// Go to where entry `i` of the code list (in listing order) is on the canvas.
    pub fn activate_code_entry(&mut self, i: usize) {
        let Some(jump) = self.code().and_then(|c| c.entry(i)).map(|e| e.jump.clone()) else {
            return;
        };
        let Some(t) = self.trace.as_mut() else { return };
        t.selected = None;
        t.jump = Some(jump.clone());
        if !jump.select && jump.node == *self.state.focus() {
            self.dispatch(Action::Select(None));
        }
        if jump.select && !jump.node.is_empty() {
            // flies to the box the pin is on
            self.dispatch(Action::Reveal(jump.node));
            return;
        }
        if jump.node != *self.state.focus() {
            self.dispatch(Action::Dive(jump.node.clone()));
        }
        self.pending_jump = Some(jump);
        self.try_jump();
    }

    /// Frame the item of a followed code entry once its module is on screen.
    fn try_jump(&mut self) {
        let Some(j) = &self.pending_jump else { return };
        if j.node != *self.state.focus() {
            self.pending_jump = None;
            return;
        }
        let Some((fp, sc)) = &self.cache.scene else {
            return;
        };
        if *fp != j.node {
            return;
        }
        let item = self.design().and_then(|d| row_item(d, sc, j.target));
        self.pending_jump = None;
        match item {
            Some(id) => {
                self.canvas.frame(&Target {
                    items: vec![id],
                    around: None,
                });
                self.sync_canvas_selection();
            }
            None => {
                self.notice = Some("that signal has no wire of its own in this view".to_owned());
            }
        }
    }

    /// What the live session knows about the sources, for the worker.
    fn source_context(&self, hashes: Option<&Arc<HashMap<PathBuf, u64>>>) -> SourceContext {
        SourceContext {
            bases: self.open.bases(),
            hashes: hashes.unwrap_or(&self.sources.hashes).clone(),
            built: self.sources.built,
        }
    }

    /// The files of the version on screen were read again and are as `hashes` say.
    fn set_source_hashes(&mut self, hashes: Arc<HashMap<PathBuf, u64>>) {
        self.sources.hashes = hashes;
        let c = self.source_context(None);
        self.send(Req::Sources(c));
    }

    /// Jump to the endpoint in row `i` of the trace list; the trace stays open.
    pub fn activate_trace_row(&mut self, i: usize) {
        let Some(t) = self.trace.as_mut() else { return };
        let Some(row) = t.result.as_ref().and_then(|r| r.rows.get(i)) else {
            return;
        };
        let (select, node) = (row.select, row.node.clone());
        t.selected = Some(i);
        t.jump = None;
        if !select && node == *self.state.focus() {
            self.dispatch(Action::Select(None));
        }
        if select {
            self.dispatch(Action::Reveal(node));
        } else if node == *self.state.focus() {
            // a driver inside the module already shown: frame it, no reload
            self.canvas.command(CanvasCmd::Fit);
        } else {
            self.dispatch(Action::Dive(node));
        }
    }

    /// Scene item named `port` (of the focus module) or `instance.port`; an instance name alone
    /// gives its box.
    pub fn find_item(&self, name: &str) -> Option<Id> {
        if self.testbench_shown() {
            return self.tb_find_item(name);
        }
        if let Some(g) = name.strip_prefix("group:") {
            return self.find_group(g).and_then(|g| g.box_id);
        }
        if let Some(g) = name.strip_prefix("chevron:") {
            return self.find_group(g).and_then(|g| g.chevron);
        }
        let (_, sc) = self.cache.scene.as_ref()?;
        let design = self.design()?;
        let key = design.module_chain(&sc.hier).ok()?.last().copied()??;
        let db = design.module(&key).ok()?;
        let inst_named = |n: &str| {
            db.instances
                .iter()
                .position(|i| db.string(i.name) == n)
                .map(|i| InstId(i as u32))
        };
        let (inst, port) = match name.split_once('.') {
            Some((i, p)) => (Some(inst_named(i)?), p),
            None => {
                if let Some(i) = inst_named(name) {
                    return sc.ids.inst_id(i);
                }
                (None, name)
            }
        };
        let pdb = match inst {
            None => db.clone(),
            Some(i) => {
                let mut h = sc.hier.clone();
                h.insts.push(i);
                let k = design.module_chain(&h).ok()?.last().copied()??;
                design.module(&k).ok()?
            }
        };
        let p = pdb.ports.iter().position(|p| pdb.string(p.name) == port)?;
        let pid = rtlv_db::PortId(p as u32);
        sc.ids.port_id(inst, pid).or_else(|| {
            // folded into a collapsed bundle
            (1..sc.ids.len() as u32).map(Id).find(|id| {
                matches!(sc.ids.get(*id), Some(IdTarget::Bundle { inst: i, members, .. })
                    if *i == inst && members.contains(&pid))
            })
        })
    }

    /// The first wire, rail or stub of the focus view standing for the net `name` (stubs
    /// first: they are what an otherwise invisible net looks like).
    pub fn net_item(&self, name: &str) -> Option<Id> {
        let (_, sc) = self.cache.scene.as_ref()?;
        let nets = || {
            (1..sc.ids.len() as u32).map(Id).filter(|id| {
                matches!(sc.ids.get(*id), Some(IdTarget::Net { .. }))
                    && sc.reference_seeds(*id).iter().any(|s| s.name == name)
            })
        };
        nets()
            .find(|id| sc.mark(*id).is_some())
            .or_else(|| nets().next())
    }

    /// Inject a camera command (scripted runs).
    pub fn inject_canvas_command(&mut self, c: CanvasCmd) {
        self.touched();
        self.canvas.command(c);
    }

    /// Fold or unfold a long value of the info panel: `what` is `instance path`,
    /// `source path` or `param NAME` of the module shown there.
    pub fn toggle_long(&mut self, what: &str) {
        let key = format!("{}:{what}", path_key(&self.info_path()));
        self.run(Cmd::ToggleText(key));
    }

    /// Inject a canvas interaction (scripted runs).
    pub fn inject_canvas_event(&mut self, ev: CanvasEvent) {
        self.touched();
        self.canvas_event(ev);
    }

    /// A scene is on screen and no background work is outstanding.
    pub fn is_ready(&self) -> bool {
        let shown = if self.testbench_shown() {
            self.tb_scene().is_some()
        } else {
            self.cache
                .scene
                .as_ref()
                .is_some_and(|(p, _)| p == self.state.focus())
        };
        self.build_rx.is_none()
            && !self.live_pending()
            && shown
            && self.service.as_ref().is_some_and(Service::is_idle)
    }

    /// Expand every bundle visible in the focus scene.
    pub fn expand_all_bundles(&mut self) {
        let keys = self.scene_bundle_keys();
        self.dispatch(Action::ExpandBundles(keys));
    }

    /// Frame statistics line of the canvas.
    pub fn hud(&self) -> String {
        self.canvas.hud()
    }

    pub fn view_info(&self) -> Option<ViewInfo> {
        self.canvas.view_info()
    }

    fn expand_set(&self) -> BTreeSet<ExpandKey> {
        self.state
            .session
            .bundle_expanded
            .iter()
            .filter_map(|(m, b)| {
                Some(ExpandKey {
                    module: ModuleKey::from_hex(m)?,
                    bundle: b.clone(),
                })
            })
            .collect()
    }

    /// Bundles (collapsed or expanded) of a node, once loaded.
    pub fn bundles_for(&self, p: &NodePath) -> Option<&PreviewData> {
        self.cache.bundles.get(p)
    }

    pub fn flags_for(&self, p: &NodePath) -> &[FlagRow] {
        self.cache.flags.get(p).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Number of bundle pills (collapsed bundles) in the current scene.
    pub fn scene_bundle_count(&self) -> usize {
        let Some((_, sc)) = &self.cache.scene else {
            return 0;
        };
        (1..sc.ids.len() as u32)
            .filter(|i| {
                matches!(sc.ids.get(Id(*i)), Some(IdTarget::Bundle { key, .. })
                    if !key.starts_with("dense:"))
            })
            .count()
    }

    /// Every bundle key of the current scene (for "expand all").
    fn scene_bundle_keys(&self) -> Vec<(String, String)> {
        let Some((_, sc)) = &self.cache.scene else {
            return Vec::new();
        };
        let mut v: BTreeSet<(String, String)> = BTreeSet::new();
        for i in 1..sc.ids.len() as u32 {
            // merged wires are expanded one at a time, not by "expand all"
            for k in sc
                .expand_keys(Id(i))
                .into_iter()
                .filter(|k| !k.bundle.starts_with("dense:"))
            {
                v.insert((k.module.to_hex(), k.bundle));
            }
        }
        v.into_iter().collect()
    }

    /// Start building / opening `source` on a background thread.
    pub fn start(&mut self, ctx: &egui::Context, source: Source) {
        self.ctx = Some(ctx.clone());
        self.service = None;
        // releases the cache before another session takes it
        self.live = None;
        self.build_rx = None;
        self.sources = SourceContext::default();
        self.use_source(&source);
        self.open.set_source(&source);
        if matches!(source, Source::Sv { .. }) {
            self.start_live(ctx, &source);
        } else {
            self.state.build = BuildState::Running("starting".into());
            self.build_rx = Some(spawn_build(source, Some(ctx.clone())));
        }
    }

    /// Use an already opened design (tests, embedding).
    pub fn attach_design(&mut self, ctx: &egui::Context, design: Arc<Design>) {
        self.ctx = Some(ctx.clone());
        self.root_names = design.roots().iter().map(|r| r.0.clone()).collect();
        self.cache = Cache::default();
        self.pending_net = None;
        self.fresh.clear();
        // a session may name a top that only an earlier run had
        if self.state.session.root >= design.roots().len() {
            let s = &mut self.state.session;
            s.root = 0;
            s.focus.clear();
            s.selection = None;
            s.expanded.clear();
        }
        self.close_trace();
        self.issues.forget();
        self.pending_jump = None;
        self.preview = None;
        self.preview_req = None;
        self.clear_signal_selection();
        self.previews = Default::default();
        self.marked = None;
        let conv = self.editor.effective();
        self.conventions = Some(conv.clone());
        let tb_of = design.clone();
        let mut svc = Service::spawn(design, self.state.session.root, conv, Some(ctx.clone()));
        svc.send(Req::Expanded(self.expand_set()));
        svc.send(Req::Arrangement(self.layout.arrangement.clone()));
        svc.send(Req::Groups(self.state.session.groups_expanded.clone()));
        svc.send(Req::Markers(self.state.session.markers));
        svc.send(Req::Sources(self.source_context(None)));
        self.service = Some(svc);
        let fx = self
            .state
            .update(Action::BuildDone("design attached".into()));
        self.apply(fx);
        self.tb_load(&tb_of, None);
    }

    pub fn service_mut(&mut self) -> Option<&mut Service> {
        self.service.as_mut()
    }

    pub fn design(&self) -> Option<&Arc<Design>> {
        self.service.as_ref().map(|s| s.design())
    }

    /// Number of node infos / children lists / scene currently cached (tests).
    pub fn cached_children(&self, p: &NodePath) -> Option<&Result<Vec<ChildRow>, String>> {
        self.cache.children.get(p)
    }

    pub fn info_for(&self, p: &NodePath) -> Option<&NodeInfo> {
        self.cache.info.get(p).and_then(|i| i.as_deref())
    }

    pub fn current_scene(&self) -> Option<&(NodePath, Arc<ModuleScene>)> {
        self.cache.scene.as_ref()
    }

    // ------------------------------------------------------------ dispatch

    pub fn dispatch(&mut self, a: Action) {
        if self.testbench_shown() {
            match &a {
                Action::Up => return self.tb_up(),
                Action::Select(None) => return self.tb_select(None),
                Action::Reveal(_)
                | Action::Dive(_)
                | Action::Breadcrumb(_)
                | Action::SwitchRoot(_)
                | Action::Select(Some(_)) => self.leave_testbench(),
                Action::SearchAccept => {
                    let s = &self.state.search;
                    if s.results.get(s.sel).is_some_and(|e| e.component.is_none()) {
                        self.leave_testbench();
                    }
                }
                _ => {}
            }
        }
        if matches!(
            a,
            Action::Select(_)
                | Action::Reveal(_)
                | Action::Dive(_)
                | Action::Up
                | Action::Breadcrumb(_)
                | Action::SearchAccept
                | Action::SwitchRoot(_)
        ) {
            self.touched();
        }
        let before = self.state.selection().cloned();
        let fx = self.state.update(a);
        self.apply(fx);
        if self.state.selection() != before.as_ref() {
            self.reveal_in_tree();
        }
    }

    fn send(&mut self, r: Req) {
        if let Some(s) = self.service.as_mut() {
            s.send(r);
        }
    }

    fn request_children(&mut self, p: &NodePath) {
        if self.cache.requested_children.insert(p.clone()) {
            self.send(Req::Children(p.clone()));
        }
    }

    fn request_info(&mut self, p: &NodePath) {
        if self.cache.requested_info.insert(p.clone()) {
            self.send(Req::Info(p.clone()));
        }
    }

    fn apply(&mut self, effects: Vec<Effect>) {
        for e in effects {
            match e {
                Effect::LoadDesign(p) => {
                    self.service = None;
                    self.live = None;
                    self.cache = Cache::default();
                    self.close_trace();
                    self.sources = SourceContext::default();
                    let source = Source::Design(p);
                    self.use_source(&source);
                    self.open.set_source(&source);
                    if let Some(ctx) = self.ctx.clone() {
                        self.build_rx = Some(spawn_build(source, Some(ctx)));
                    }
                }
                Effect::ShowScene(p) => {
                    if self.cache.scene.as_ref().is_some_and(|s| s.0 != p) {
                        self.clear_signal_selection();
                        self.previews = Default::default();
                    }
                    let mut prefix = NodePath::new();
                    self.request_children(&prefix.clone());
                    self.pending_net = None;
                    for i in &p {
                        prefix.push(*i);
                        self.request_children(&prefix.clone());
                    }
                    self.send(Req::Scene(p));
                }
                Effect::FlyTo(p) => {
                    self.pending_fly = Some(p);
                    self.try_fly();
                }
                Effect::RequestInfo(p) => self.request_info(&p),
                Effect::Search(q) => self.send(Req::Search(q)),
                Effect::SceneOptions { raw, show_globals } => {
                    self.view_epoch += 1;
                    self.send(Req::Options { raw, show_globals });
                    // everything derived from the options is stale
                    self.cache.refresh();
                    if self.service.is_some() && self.cache.scene.is_some() {
                        let f = self.state.focus().clone();
                        self.send(Req::Scene(f));
                    }
                }
                Effect::Bundles => {
                    self.view_epoch += 1;
                    let set = self.expand_set();
                    self.send(Req::Expanded(set));
                    self.cache.requested_info.clear();
                    if self.service.is_some() && self.cache.scene.is_some() {
                        let f = self.state.focus().clone();
                        self.send(Req::Scene(f));
                    }
                }
                Effect::Groups => self.push_groups(),
                Effect::RevealComponent(p) => self.tb_reveal(&p),
                Effect::HighlightNet(p, net) => {
                    self.close_trace();
                    self.pending_net = Some((p, net));
                    self.try_net();
                }
                Effect::SwitchRoot => self.switch_root(),
                Effect::Markers(on) => {
                    self.view_epoch += 1;
                    if !on {
                        self.clear_issue();
                    }
                    self.send(Req::Markers(on));
                    if self.service.is_some() && self.cache.scene.is_some() {
                        let f = self.state.focus().clone();
                        self.send(Req::Scene(f));
                    }
                }
                // picked up by the colour cross-fade at the start of the next frame
                Effect::ApplyTheme(_) => {}
                Effect::CopyText(t) => {
                    if let Some(c) = &self.ctx {
                        c.copy_text(t.clone());
                    }
                    self.last_copied = Some(t);
                }
                Effect::SaveSession => {
                    if let Some(p) = &self.session_path {
                        let _ = self.state.session.save(p);
                    }
                }
            }
        }
        self.sync_canvas_selection();
    }

    fn sync_canvas_selection(&mut self) {
        let id = self
            .trace_row_item()
            .or_else(|| self.issue_item())
            .or_else(|| self.selection_scene_id())
            .or_else(|| self.selected_group_item())
            .or_else(|| self.traced_net_item());
        self.canvas.set_selection(id);
    }

    fn selection_scene_id(&self) -> Option<Id> {
        let sel = self.state.selection()?;
        let (fp, sc) = self.cache.scene.as_ref()?;
        if sel.is_empty() || sel[..sel.len() - 1] != fp[..] {
            return None;
        }
        sc.ids.inst_id(InstId(*sel.last()?))
    }

    // ------------------------------------------------------------ background results

    /// Process finished background work. Call once per frame (cheap, never blocks).
    pub fn pump(&mut self) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.build_rx {
            msgs.extend(rx.try_iter());
        }
        for m in msgs {
            self.handle_build_msg(m);
        }
        let resps = self.service.as_mut().map(Service::poll).unwrap_or_default();
        self.handle_responses(resps);
        self.pump_live();
        self.poll_launches();
        self.poll_overlay();
    }

    /// Apply a message from the build thread (public so tests can inject failures).
    pub fn handle_build_msg(&mut self, m: BuildMsg) {
        match m {
            BuildMsg::Progress(s) => self.dispatch(Action::BuildProgress(s)),
            BuildMsg::Failed { message, diags } => {
                self.build_rx = None;
                self.dispatch(Action::BuildFailed { message, diags });
            }
            BuildMsg::Done {
                design,
                summary,
                index,
            } => {
                self.sources.built = std::fs::metadata(index).and_then(|m| m.modified()).ok();
                self.build_rx = None;
                self.build_summary = Some(summary);
                if let Some(ctx) = self.ctx.clone() {
                    self.attach_design(&ctx, design);
                }
            }
        }
    }

    /// Test helper: wait for the service to answer everything outstanding, then pump.
    pub fn settle(&mut self, timeout: std::time::Duration) {
        for _ in 0..8 {
            let resps = match self.service.as_mut() {
                Some(s) => s.wait(timeout),
                None => Vec::new(),
            };
            let had = !resps.is_empty();
            self.handle_responses(resps);
            self.pump();
            if !had && self.service.as_ref().is_none_or(Service::is_idle) {
                break;
            }
        }
    }

    fn handle_responses(&mut self, resps: Vec<Resp>) {
        for r in resps {
            match r {
                Resp::Children(p, res) => {
                    self.cache.children.insert(p, res);
                }
                Resp::Info(p, i, f) => {
                    self.cache.flags.insert(p.clone(), f);
                    self.cache.info.insert(p, i);
                }
                Resp::Bundles(p, d) => {
                    self.cache.bundles.insert(p, d);
                }
                Resp::Preview(p, fp, d) => {
                    self.conventions_preview(&p, fp, &d);
                    if self.preview_req.as_ref() == Some(&(p.clone(), fp)) {
                        self.preview = Some(PreviewState {
                            path: p,
                            fingerprint: fp,
                            data: d,
                        });
                    }
                }
                Resp::Trace(p, id, res) => {
                    let current = self.cache.scene.as_ref().map(|s| s.1.clone());
                    if let Some(t) = self.trace.as_mut()
                        && t.path == p
                        && t.id == id
                    {
                        match current {
                            Some(sc) if Arc::ptr_eq(&sc, &t.origin) => {
                                self.canvas.set_highlight(res.lit.clone());
                                t.result = Some(*res);
                            }
                            // the view moved on while the trace was computed
                            Some(sc) => {
                                let nets = res.wired.clone();
                                t.result = Some(*res);
                                self.send(Req::Highlight(sc, nets));
                            }
                            None => t.result = Some(*res),
                        }
                    }
                }
                Resp::Highlight(sc, ids) => {
                    let is = |s: &Option<(NodePath, Arc<ModuleScene>)>| {
                        s.as_ref().is_some_and(|s| Arc::ptr_eq(&s.1, &sc))
                    };
                    if is(&self.cache.next_scene) {
                        let (p, sc) = self.cache.next_scene.take().expect("checked");
                        // the trace may have been closed or replaced meanwhile
                        let traced = self.trace.as_ref().is_some_and(|t| t.result.is_some());
                        if &p == self.state.focus() {
                            self.show_scene(p, sc, if traced { ids } else { HashSet::new() });
                        }
                    } else if self.trace.is_some() && is(&self.cache.scene) {
                        self.canvas.set_highlight(ids);
                    }
                }
                Resp::Search(q, hits) => {
                    let mut tb = self.tb_hits(&q);
                    let hits = if self.testbench_shown() {
                        tb.extend(hits);
                        tb
                    } else {
                        hits.into_iter().chain(tb).collect()
                    };
                    self.dispatch(Action::SearchResults(q, hits))
                }
                Resp::Suggest(p, d) => {
                    self.cache.suggestions.insert(p, d);
                }
                Resp::Inferred(seq, res) => self.inferred(seq, res),
                // only asked of a worker preparing a new version
                Resp::Retraced(_) | Resp::Changes(..) => {}
                Resp::Code(i, seed, data) => {
                    if let Some(t) = self.trace.as_mut()
                        && t.member == i
                        && let Some(r) = t.result.as_mut()
                        && r.signals.get(i).is_some_and(|s| s.1 == seed)
                    {
                        r.member = i;
                        r.code = Some(data);
                    }
                }
                Resp::Issues(p, r) => {
                    self.cache.issues.insert(p, r);
                }
                Resp::DesignIssues(r) => self.cache.design_issues = Some(r),
                Resp::Scene(p, Ok(sc)) => {
                    if &p == self.state.focus() {
                        match self.trace.as_ref().and_then(TraceView::shown_nets) {
                            Some(nets) => {
                                self.send(Req::Highlight(sc.clone(), nets));
                                self.cache.next_scene = Some((p, sc));
                            }
                            None => {
                                self.cache.next_scene = None;
                                self.show_scene(p, sc, HashSet::new());
                            }
                        }
                    }
                }
                Resp::Scene(p, Err(msg)) => {
                    if &p == self.state.focus() {
                        eprintln!("rtlv: cannot show {p:?}: {msg}");
                        self.dispatch(Action::FocusInvalid(p));
                    }
                }
            }
        }
        self.try_issue();
        self.try_jump();
        // keep the panels fed
        if self.service.is_some() && self.state.session.markers {
            let focus = self.state.focus().clone();
            if self.cache.requested_issues.insert(focus.clone()) {
                self.send(Req::Issues(focus));
            }
            if self.issues.open && !self.cache.requested_design_issues {
                self.cache.requested_design_issues = true;
                self.send(Req::DesignIssues);
            }
        }
        let want = self
            .state
            .selection()
            .cloned()
            .unwrap_or_else(|| self.state.focus().clone());
        if self.service.is_some() {
            self.request_info(&want);
            if self.cache.requested_bundles.insert(want.clone()) {
                self.send(Req::Bundles(want.clone()));
            }
            if !self.state.session.raw && self.cache.requested_suggestions.insert(want.clone()) {
                self.send(Req::Suggest(want));
            }
        }
    }

    /// Put a new focus scene on screen, already highlighted.
    fn show_scene(&mut self, p: NodePath, sc: Arc<ModuleScene>, lit: HashSet<Id>) {
        if self.cache.scene.as_ref().is_some_and(|s| s.0 != p) {
            self.clear_new();
        }
        self.canvas.set_scene(sc.clone().into());
        let enterable = self.enterable(&sc);
        self.canvas.set_enterable(enterable);
        let lit = if self.trace.is_none() {
            self.issue_lit(&p, &sc)
        } else {
            lit
        };
        self.canvas.set_highlight(lit);
        self.marked = None;
        self.groups_to_tree(&p, &sc);
        self.cache.scene = Some((p, sc));
        self.sync_canvas_selection();
        self.try_fly();
        self.try_group_fly();
        self.try_net();
    }

    /// Child boxes that zooming may enter: modules that contain instances.
    fn enterable(&self, sc: &ModuleScene) -> HashSet<Id> {
        let Some(design) = self.design() else {
            return HashSet::new();
        };
        let db = design
            .module_chain(&sc.hier)
            .ok()
            .and_then(|c| c.last().copied().flatten())
            .and_then(|k| design.module(&k).ok());
        let Some(db) = db else {
            return HashSet::new();
        };
        db.instances
            .iter()
            .enumerate()
            .filter(|(_, i)| match i.child {
                ChildRef::Resolved { key, .. } => {
                    design.module(&key).is_ok_and(|m| !m.instances.is_empty())
                }
                ChildRef::Unresolved { .. } => false,
            })
            .filter_map(|(i, _)| sc.ids.inst_id(InstId(i as u32)))
            .collect()
    }

    /// Trace the net a search hit asked for, once its module is on screen.
    fn try_net(&mut self) {
        let Some((p, net)) = self.pending_net.clone() else {
            return;
        };
        let Some((fp, sc)) = self.cache.scene.clone() else {
            return;
        };
        let Some(design) = self.design().cloned() else {
            return;
        };
        if fp != p {
            return;
        }
        self.pending_net = None;
        let net = NetId(net);
        let item = row_item(&design, &sc, RowTarget::Net(net));
        if item.is_none() {
            self.notice = Some(
                "that net has no wire of its own in this view; see the signal trace".to_owned(),
            );
        }
        let id = item.unwrap_or(Id(0));
        self.open_trace(fp.clone(), id, sc.clone(), Some(net));
        self.send(Req::TraceNet(fp, sc, net, id));
    }

    /// Start the signal panel on item `id` of the scene `sc` of module `path`.
    fn open_trace(&mut self, path: NodePath, id: Id, sc: Arc<ModuleScene>, net: Option<NetId>) {
        self.issues.forget();
        self.pending_jump = None;
        self.canvas.set_highlight(HashSet::new());
        self.trace = Some(TraceView {
            path,
            id,
            result: None,
            selected: None,
            expand: panel_expand(&sc, id),
            origin: sc,
            downstream: false,
            net,
            member: 0,
            jump: None,
        });
        self.sync_canvas_selection();
    }

    /// Scene item of the net found by search, while its module is shown.
    fn traced_net_item(&self) -> Option<Id> {
        let t = self.trace.as_ref()?;
        let net = t.net?;
        let (fp, sc) = self.cache.scene.as_ref()?;
        if *fp != t.path || t.selected.is_some() || t.jump.is_some() {
            return None;
        }
        row_item(self.design()?, sc, RowTarget::Net(net))
    }

    /// Fly to the pending target once the scene of its parent is the current one.
    fn try_fly(&mut self) {
        let Some(p) = self.pending_fly.clone() else {
            return;
        };
        let Some((fp, sc)) = &self.cache.scene else {
            return;
        };
        if p.len() == fp.len() + 1 && p[..fp.len()] == fp[..] {
            self.pending_fly = None;
            if let Some(id) = sc.ids.inst_id(InstId(p[p.len() - 1])) {
                self.canvas.fly_to(id);
            }
        }
    }

    fn canvas_event(&mut self, ev: CanvasEvent) {
        if self.testbench_shown() {
            return self.tb_canvas_event(ev);
        }
        let Some((fp, sc)) = self.cache.scene.clone() else {
            return;
        };
        let child_of = |id: Id| -> Option<NodePath> {
            let inst = match sc.ids.get(id)? {
                IdTarget::Module { inst: Some(i) } => *i,
                IdTarget::Port { inst: Some(i), .. } => *i,
                IdTarget::GhostPort { inst, .. } => *inst,
                IdTarget::Bundle { inst: Some(i), .. } => *i,
                _ => return None,
            };
            let mut p = fp.clone();
            p.push(inst.0);
            Some(p)
        };
        match ev {
            CanvasEvent::Toggle(id) => self.toggle_signals(&fp, &sc, id),
            CanvasEvent::BoxSelect(r) => self.box_select(&fp, &sc, r),
            CanvasEvent::Moved { def_name, key, pos } => self.item_moved(&def_name, &key, pos),
            CanvasEvent::Context(id) => {
                let at = self
                    .ctx
                    .as_ref()
                    .and_then(|c| c.input(|i| i.pointer.interact_pos()))
                    .unwrap_or_default();
                self.open_group_menu(id, at);
            }
            CanvasEvent::Click(id) => {
                self.clear_issue();
                self.anchor_selection(&fp, &sc, id);
                if self.group_click(&sc, id, false) {
                    return;
                }
                if let Some(p) = child_of(id) {
                    self.dispatch(Action::Select(Some(p)));
                }
                if matches!(
                    sc.ids.get(id),
                    Some(
                        IdTarget::Port { .. }
                            | IdTarget::Bundle { .. }
                            | IdTarget::Net { .. }
                            | IdTarget::Edge { .. }
                            | IdTarget::GhostPort { .. }
                    )
                ) {
                    self.open_trace(fp.clone(), id, sc.clone(), None);
                    self.send(Req::Trace(fp, sc, id));
                }
            }
            CanvasEvent::DoubleClick(id) => {
                if self.group_click(&sc, id, true) {
                    return;
                }
                match child_of(id) {
                    Some(p) => self.dive_if_resolved(p),
                    None => self.canvas.command(CanvasCmd::Fit),
                }
            }
            CanvasEvent::ZoomInto(id) => {
                if let Some(p) = child_of(id) {
                    self.dive_if_resolved(p);
                }
            }
            CanvasEvent::ZoomOut => {
                if !self.state.focus().is_empty() {
                    self.dispatch(Action::Up);
                }
            }
            CanvasEvent::Background => {
                self.clear_issue();
                self.clear_signal_selection();
                self.deselect_group();
                self.dispatch(Action::Select(None));
            }
        }
    }

    fn dive_if_resolved(&mut self, p: NodePath) {
        let Some((inst, parent)) = p.split_last() else {
            return;
        };
        let resolved = self
            .cache
            .children
            .get(parent)
            .and_then(|r| r.as_ref().ok())
            .and_then(|rows| rows.iter().find(|r| r.inst == *inst))
            .is_none_or(|r| r.resolved);
        if resolved {
            self.dispatch(Action::Dive(p));
        }
    }

    // ------------------------------------------------------------ drawing

    fn system_dark(ctx: &egui::Context) -> bool {
        ctx.input(|i| i.raw.system_theme)
            .map(|t| t == egui::Theme::Dark)
            .unwrap_or(true)
    }

    /// Follow the theme preference, cross-fading chrome and canvas together.
    fn update_theme(&mut self, ctx: &egui::Context) {
        if !self.fonts_installed {
            install_fonts(ctx);
            self.fonts_installed = true;
            ctx.request_repaint();
        }
        let dark = self.state.session.theme.is_dark(Self::system_dark(ctx));
        let changed = match &mut self.colors {
            None => {
                self.colors = Some((dark, ThemeTransition::new(render_theme(dark))));
                true
            }
            Some((d, tr)) => {
                let flip = *d != dark;
                if flip {
                    *d = dark;
                    tr.set(render_theme(dark));
                }
                let fading = tr.is_animating();
                if fading {
                    tr.update(ctx.input(|i| i.stable_dt).min(0.1));
                    ctx.request_repaint();
                }
                flip || fading
            }
        };
        if changed && let Some((_, tr)) = &self.colors {
            self.theme = tr.current();
            apply_style(ctx, &self.theme);
            self.canvas.set_theme(&self.theme);
        }
    }

    /// One full UI frame.
    pub fn ui(&mut self, ctx: &egui::Context) {
        self.ctx.get_or_insert_with(|| ctx.clone());
        self.note_input(ctx);
        self.pump();
        self.update_theme(ctx);

        let mut out = Out::default();
        self.keyboard(ctx, &mut out);

        let t = self.theme.clone();
        egui::TopBottomPanel::top("top")
            .frame(panels::bar_frame(&t, 8))
            .show(ctx, |ui| self.top_bar(ui, &mut out));
        egui::TopBottomPanel::bottom("status")
            .frame(panels::bar_frame(&t, 3))
            .show(ctx, |ui| self.status_bar(ui));
        // the side panels never squeeze the canvas out of a narrow window
        let width = ctx.screen_rect().width();
        egui::SidePanel::left("tree")
            .frame(panels::side_frame(&t))
            .default_width(228.0)
            .width_range(150.0..=(width * 0.28).clamp(150.0, 520.0))
            .show(ctx, |ui| self.tree_panel(ui, &mut out));
        let info = egui::SidePanel::right("info")
            .frame(panels::side_frame(&t))
            .default_width(290.0)
            .width_range(200.0..=(width * 0.32).clamp(200.0, 560.0))
            .show(ctx, |ui| self.right_panel(ui, &mut out));
        self.info_rect = Some(info.response.rect);
        // between the side panels, under the canvas
        self.live_panels(ctx, &mut out);
        self.tb_strip(ctx, &mut out);
        if self.trace.is_some() {
            egui::TopBottomPanel::bottom("trace")
                .frame(panels::side_frame(&t))
                .resizable(true)
                .default_height((ctx.screen_rect().height() * 0.36).clamp(250.0, 380.0))
                .height_range(120.0..=600.0)
                .show(ctx, |ui| self.trace_panel(ui, &mut out));
        }
        let events = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(crate::theme::color(t.bg)))
            .show(ctx, |ui| self.central(ui, &mut out))
            .inner;
        if self.state.search.open {
            self.search_palette(ctx, &mut out);
        }
        if self.editor_open {
            self.conventions_window(ctx);
        }
        self.bundle_dialog(ctx);
        if !self.testbench_shown() {
            self.group_menu(ctx, &mut out);
        }
        self.open_failure_card(ctx);

        if std::mem::take(&mut out.expand_all) {
            let keys = self.scene_bundle_keys();
            out.actions.push(Action::ExpandBundles(keys));
        }
        if std::mem::take(&mut out.close_trace) {
            self.close_trace();
        }
        if std::mem::take(&mut out.open_conventions) {
            self.show_conventions();
            ctx.request_repaint();
        }
        if std::mem::take(&mut out.toggle_fullscreen) {
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        }
        for p in std::mem::take(&mut out.want_children) {
            self.request_children(&p);
        }
        if let Some(on) = out.trace_downstream.take() {
            self.set_trace_downstream(on);
        }
        if let Some(i) = out.trace_row.take() {
            self.activate_trace_row(i);
            ctx.request_repaint();
        }
        for a in std::mem::take(&mut out.actions) {
            self.dispatch(a);
        }
        for c in std::mem::take(&mut out.canvas) {
            self.canvas.command(c);
            ctx.request_repaint();
        }
        for e in events {
            self.canvas_event(e);
        }
        for c in std::mem::take(&mut out.cmds) {
            self.run(c);
            ctx.request_repaint();
        }
        if self.previews.hovered != out.hovered_suggestion {
            self.previews.hovered = out.hovered_suggestion.take();
            ctx.request_repaint();
        }
        // back from the editor: what is shown may have been saved meanwhile
        let back = ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(true)))
        });
        if back {
            self.refresh_code();
        }
        self.sync_marks(ctx);
        self.refresh_preview();
        self.window_edges(ctx);
        if self.build_rx.is_some() || self.service.as_ref().is_some_and(|s| !s.is_idle()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn run(&mut self, c: Cmd) {
        match c {
            Cmd::UndoLayout => self.undo_layout(),
            Cmd::ResetLayout => self.reset_layout(),
            Cmd::SelectionTarget(m) => self.set_selection_target(m),
            Cmd::OpenBundle => self.open_bundle_dialog(),
            Cmd::ClearSelection => {
                self.clear_signal_selection();
                self.previews.pinned = None;
            }
            Cmd::Candidate(i) => self.choose_candidate(i),
            Cmd::SaveBundle(l) => self.save_bundle(l),
            Cmd::CloseBundle => self.dialog = None,
            Cmd::Live(a) => self.live_action(a),
            Cmd::Member(i) => self.pick_member(i),
            Cmd::CodeEntry(i) => self.activate_code_entry(i),
            Cmd::ShowIssues(on) => self.show_issues(on),
            Cmd::IssueScope(design) => self.set_issue_scope(design),
            Cmd::Issue(i) => self.focus_issue((*i).clone()),
            Cmd::ClearIssue => self.clear_issue(),
            Cmd::Tb(c) => self.tb_cmd(c),
            Cmd::Group(c) => self.group_cmd(c),
            Cmd::OpenSource(file, line, col) => self.open_in_editor(&file, line, col),
            Cmd::ChooseEditor(k) => self.choose_editor(k),
            Cmd::PreviewSuggestion(s) => self.preview_suggestion(s),
            Cmd::AcceptSuggestion(s, l) => self.accept_suggestion(&s, l),
            Cmd::DismissSuggestion(f) => self.dismiss_suggestion(&f),
            Cmd::ToggleText(k) => {
                if !self.expanded_text.remove(&k) {
                    self.expanded_text.insert(k);
                }
            }
        }
    }

    /// Hand the canvas the selected signals and previewed suggestion members.
    fn sync_marks(&mut self, ctx: &egui::Context) {
        let mut set = HashSet::new();
        if let Some((_, sc)) = &self.cache.scene {
            self.selection_marks(sc, &mut set);
            self.preview_marks(sc, &mut set);
        }
        if self.marked.as_ref() != Some(&set) {
            self.canvas.set_marked(set.clone());
            self.marked = Some(set);
            ctx.request_repaint();
        }
    }

    /// Scene item of the n-th merged wire or connector of the focus module (scripted runs).
    pub fn merged_wire(&self, n: usize) -> Option<Id> {
        let (_, sc) = self.cache.scene.as_ref()?;
        (1..sc.ids.len() as u32)
            .map(Id)
            .filter(|id| sc.merged(*id).is_some())
            .nth(n)
    }

    /// Items the canvas draws as selected: the signal selection and previewed suggestions.
    pub fn marked_items(&self) -> HashSet<Id> {
        self.marked.clone().unwrap_or_default()
    }

    /// Screen rectangle (logical points) of a named item of the focus view (see
    /// [`App::find_item`]), as the canvas last showed it.
    pub fn item_screen_rect(&self, name: &str) -> Option<egui::Rect> {
        let id = self.find_item(name)?;
        self.id_screen_rect(id)
    }

    /// Screen rectangle of item `id` of the scene on screen.
    pub fn id_screen_rect(&self, id: Id) -> Option<egui::Rect> {
        let sc = self
            .canvas
            .shown_scene()
            .or_else(|| Some(self.cache.scene.as_ref()?.1.clone().into()))?;
        let world = sc
            .movable()
            .iter()
            .find(|m| m.1 == id)
            .map(|m| m.2)
            .or_else(|| {
                let mut b: Option<[f32; 4]> = None;
                for q in sc.render_scene().rects.iter().filter(|q| q.id == id.0) {
                    let [x, y, w, h] = q.rect;
                    let u = b.map_or([x, y, x + w, y + h], |b| {
                        [b[0].min(x), b[1].min(y), b[2].max(x + w), b[3].max(y + h)]
                    });
                    b = Some(u);
                }
                b.map(|b| [b[0], b[1], b[2] - b[0], b[3] - b[1]])
            })?;
        self.canvas.screen_rect(world)
    }

    fn keyboard(&mut self, ctx: &egui::Context, out: &mut Out) {
        let open = self.state.search.open;
        let wants_kb = ctx.wants_keyboard_input();
        let tracing = self.trace.is_some();
        let issue = self.has_issue_focus();
        let tb = self.testbench_shown();
        let tb_sel = tb && self.tb_selection().is_some();
        let selection = self.state.selection().cloned().filter(|_| !tb);
        let dialog = self.dialog.is_some();
        let picked =
            !self.picked.is_empty() || self.picked.has_blocks() || self.previews.pinned.is_some();
        let menu = self.group_menu_open();
        let group_sel = self.selected_group().is_some();
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::K) || i.consume_key(Modifiers::CTRL, Key::K) {
                out.actions.push(Action::OpenSearch);
            }
            if i.consume_key(Modifiers::NONE, Key::F11) {
                out.toggle_fullscreen = true;
            }
            if open {
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    out.actions.push(Action::CloseSearch);
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    out.actions.push(Action::SearchMove(1));
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    out.actions.push(Action::SearchMove(-1));
                }
                if i.consume_key(Modifiers::NONE, Key::Enter) {
                    out.actions.push(Action::SearchAccept);
                }
                return;
            }
            if dialog && i.consume_key(Modifiers::NONE, Key::Escape) {
                out.cmds.push(Cmd::CloseBundle);
            }
            if wants_kb {
                return;
            }
            if menu && i.consume_key(Modifiers::NONE, Key::Escape) {
                out.cmds.push(Cmd::Group(groups::GroupCmd::CloseMenu));
            }
            if !tb {
                self.group_keys(i, out);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Z) || i.consume_key(Modifiers::CTRL, Key::Z) {
                out.cmds.push(Cmd::UndoLayout);
            }
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                out.actions.push(Action::Up);
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                if picked {
                    out.cmds.push(Cmd::ClearSelection);
                } else if tracing {
                    out.close_trace = true;
                } else if issue {
                    out.cmds.push(Cmd::ClearIssue);
                } else if group_sel {
                    out.cmds.push(Cmd::Group(groups::GroupCmd::Deselect));
                } else if selection.is_some() || tb_sel {
                    out.actions.push(Action::Select(None));
                }
            }
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                if let Some(s) = &selection {
                    out.actions.push(Action::Dive(s.clone()));
                } else if tb_sel {
                    out.cmds.push(Cmd::Tb(testbench::TbCmd::DiveSelected));
                }
            }
            for (key, cmd) in [
                (Key::F, CanvasCmd::Fit),
                (Key::Plus, CanvasCmd::ZoomIn),
                (Key::Equals, CanvasCmd::ZoomIn),
                (Key::Minus, CanvasCmd::ZoomOut),
                (Key::Num0, CanvasCmd::ActualSize),
                (Key::ArrowLeft, CanvasCmd::Pan(-1.0, 0.0)),
                (Key::ArrowRight, CanvasCmd::Pan(1.0, 0.0)),
                (Key::ArrowUp, CanvasCmd::Pan(0.0, -1.0)),
                (Key::ArrowDown, CanvasCmd::Pan(0.0, 1.0)),
            ] {
                if i.consume_key(Modifiers::NONE, key) {
                    out.canvas.push(cmd);
                }
            }
        });
    }

    fn node_name(&self, p: &NodePath) -> String {
        if p.is_empty() {
            return self
                .root_names
                .get(self.state.session.root)
                .cloned()
                .unwrap_or_else(|| "(no design)".into());
        }
        let parent = p[..p.len() - 1].to_vec();
        self.cache
            .children
            .get(&parent)
            .and_then(|r| r.as_ref().ok())
            .and_then(|rows| rows.iter().find(|r| r.inst == p[p.len() - 1]))
            .map(|r| r.name.clone())
            .unwrap_or_else(|| format!("#{}", p[p.len() - 1]))
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
    }
}
