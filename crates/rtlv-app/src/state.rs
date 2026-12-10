//! Pure UI state (no egui types): `AppState::update(Action) -> Vec<Effect>`.
//!
//! Nodes of the hierarchy are addressed by a [`NodePath`]: the instance ids (`InstId.0`) from
//! the design root. The empty path is the root module itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub type NodePath = Vec<u32>;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    pub const ALL: [ThemePref; 3] = [ThemePref::System, ThemePref::Light, ThemePref::Dark];
    pub fn label(self) -> &'static str {
        match self {
            ThemePref::System => "System",
            ThemePref::Light => "Light",
            ThemePref::Dark => "Dark",
        }
    }
    /// Resolve to dark (`true`) / light given the system preference.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            ThemePref::System => system_dark,
            ThemePref::Light => false,
            ThemePref::Dark => true,
        }
    }
}

/// A dismissed grouping suggestion, as it was offered.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Dismissed {
    /// Definition name of the module.
    pub module: String,
    pub name: String,
    pub signals: Vec<String>,
}

/// Persisted part of the state ("URL-like" session file).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Session {
    pub version: u32,
    /// Design directory (containing `index.json`) or the index file itself.
    pub design: Option<PathBuf>,
    pub root: usize,
    pub focus: NodePath,
    pub selection: Option<NodePath>,
    pub theme: ThemePref,
    pub expanded: BTreeSet<NodePath>,
    /// Expanded bundles, remembered per module definition: `(module key hex, "kind:name")`.
    pub bundle_expanded: BTreeSet<(String, String)>,
    /// `true` = raw (no conventions / bundling).
    pub raw: bool,
    pub show_globals: bool,
    pub show_hud: bool,
    /// The suggestions panel is unfolded.
    pub suggestions_open: bool,
    /// Fingerprints of dismissed grouping suggestions.
    pub dismissed: BTreeSet<String>,
    /// What the dismissed suggestions were, by fingerprint (to list and restore them).
    pub dismissed_info: BTreeMap<String, Dismissed>,
    /// Follow edits: after a save, go to the edited module and frame what was added.
    pub follow: bool,
    /// Mark unconnected items, draw unused nets as stubs and offer the Issues list.
    pub markers: bool,
    /// The signal panel shows drivers and loads rather than the code.
    pub trace_rows: bool,
    /// The testbench view is shown instead of the RTL one (ADR-0013).
    pub testbench: bool,
    /// Focus and selected component of the testbench view (full paths, `uvm_test_top...`).
    pub tb_focus: String,
    pub tb_selection: Option<String>,
    /// The test chosen in the test picker.
    pub uvm_test: Option<String>,
    /// Expanded instance groups (ADR-0015): module definition name -> group ids. Groups are
    /// collapsed unless listed.
    pub groups_expanded: BTreeMap<String, BTreeSet<String>>,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            version: 1,
            design: None,
            root: 0,
            focus: Vec::new(),
            selection: None,
            theme: ThemePref::System,
            expanded: BTreeSet::new(),
            bundle_expanded: BTreeSet::new(),
            raw: false,
            show_globals: true,
            show_hud: true,
            suggestions_open: true,
            dismissed: BTreeSet::new(),
            dismissed_info: BTreeMap::new(),
            follow: true,
            markers: true,
            trace_rows: false,
            testbench: false,
            tb_focus: String::new(),
            tb_selection: None,
            uvm_test: None,
            groups_expanded: BTreeMap::new(),
        }
    }
}

impl Session {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("session serializes")
    }
    pub fn from_json(s: &str) -> Result<Session, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path)
    }
    /// Load; a missing or corrupt file yields the default session (second value = warning).
    pub fn load(path: &Path) -> (Session, Option<String>) {
        match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Session::default(), None),
            Err(e) => (Session::default(), Some(format!("session unreadable: {e}"))),
            Ok(t) => match Session::from_json(&t) {
                Ok(s) => (s, None),
                Err(e) => (
                    Session::default(),
                    Some(format!("session file ignored: {e}")),
                ),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagLine {
    pub severity: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum BuildState {
    #[default]
    Idle,
    Running(String),
    Ready(String),
    Failed {
        message: String,
        diags: Vec<DiagLine>,
    },
}

/// One search result row (already mapped from the scene's `Hit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEntry {
    pub label: String,
    pub kind: String,
    pub path: NodePath,
    /// Instance/module hits select the node; port/net hits only focus the owning module.
    pub select: bool,
    /// The net (of the module at `path`) a net hit stands for: it is highlighted.
    pub net: Option<u32>,
    /// A testbench component (full path); `path` is unused then.
    pub component: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    pub results: Vec<SearchEntry>,
    pub sel: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Open a design (directory / index.json).
    Open(PathBuf),
    Select(Option<NodePath>),
    /// Tree click / search jump on an instance: focus its parent, select it, fly the camera.
    Reveal(NodePath),
    /// Make `path` the focus module.
    Dive(NodePath),
    Up,
    /// Breadcrumb click: focus the ancestor at `depth` (0 = root).
    Breadcrumb(usize),
    SetFilter(String),
    ToggleExpand(NodePath),
    /// Flip one bundle (`module key hex`, `kind:name`) of a module definition.
    ToggleBundle(String, String),
    /// Expand all of these bundles (global "expand all").
    ExpandBundles(Vec<(String, String)>),
    /// Global "collapse all".
    CollapseAllBundles,
    /// Expand (`Some(true)`), collapse or flip (`None`) instance group `id` of module
    /// definition `def` (ADR-0015).
    SetGroupExpanded {
        def: String,
        id: String,
        open: Option<bool>,
    },
    OpenSearch,
    CloseSearch,
    SetSearchQuery(String),
    SearchResults(String, Vec<SearchEntry>),
    SearchMove(i32),
    SearchAccept,
    SetTheme(ThemePref),
    ToggleRaw,
    ToggleGlobals,
    ToggleHud,
    ToggleFollow,
    ToggleMarkers,
    /// Which tab of the signal panel is shown (`true`: drivers and loads).
    SetTraceRows(bool),
    /// Show another top of the design.
    SwitchRoot(usize),
    ToggleSuggestions,
    DismissSuggestion(String),
    /// Forget these dismissals.
    RestoreSuggestions(Vec<String>),
    Copy(String),
    BuildProgress(String),
    BuildDone(String),
    BuildFailed {
        message: String,
        diags: Vec<DiagLine>,
    },
    /// The focus could not be built (stale session): fall back to the root.
    FocusInvalid(NodePath),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    LoadDesign(PathBuf),
    ShowScene(NodePath),
    FlyTo(NodePath),
    RequestInfo(NodePath),
    Search(String),
    /// Trace and highlight this net of the module at the path.
    HighlightNet(NodePath, u32),
    /// Show this testbench component (search hit): its parent's view, selected.
    RevealComponent(String),
    SceneOptions {
        raw: bool,
        show_globals: bool,
    },
    /// The expanded-bundle set changed (`session.bundle_expanded`): push it and re-lay out.
    Bundles,
    /// The expanded instance groups changed (`session.groups_expanded`): push and re-lay out.
    Groups,
    ApplyTheme(ThemePref),
    /// The unconnected markers were switched: push it and redraw.
    Markers(bool),
    /// Another top is shown (`session.root`): every path means something else now.
    SwitchRoot,
    CopyText(String),
    SaveSession,
}

#[derive(Clone, Debug, Default)]
pub struct AppState {
    pub session: Session,
    pub filter: String,
    pub search: SearchState,
    pub build: BuildState,
}

/// Does tree row `name` pass `filter` (case-insensitive substring; empty matches all)?
pub fn filter_matches(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(&filter.to_lowercase())
}

impl AppState {
    pub fn new(session: Session) -> Self {
        AppState {
            session,
            ..Default::default()
        }
    }

    pub fn focus(&self) -> &NodePath {
        &self.session.focus
    }

    pub fn selection(&self) -> Option<&NodePath> {
        self.session.selection.as_ref()
    }

    pub fn is_expanded(&self, p: &NodePath) -> bool {
        self.session.expanded.contains(p)
    }

    /// Effects to bring the views in sync with the current state (after load / restore).
    pub fn sync_effects(&self) -> Vec<Effect> {
        let mut fx = vec![
            Effect::ApplyTheme(self.session.theme),
            Effect::SceneOptions {
                raw: self.session.raw,
                show_globals: self.session.show_globals,
            },
            Effect::ShowScene(self.session.focus.clone()),
        ];
        if let Some(sel) = &self.session.selection {
            fx.push(Effect::RequestInfo(sel.clone()));
        }
        fx
    }

    fn set_focus(&mut self, path: NodePath, fx: &mut Vec<Effect>) {
        self.session.focus = path.clone();
        fx.push(Effect::ShowScene(path));
    }

    fn select(&mut self, sel: Option<NodePath>, fx: &mut Vec<Effect>) {
        if let Some(p) = &sel {
            fx.push(Effect::RequestInfo(p.clone()));
        }
        self.session.selection = sel;
    }

    pub fn update(&mut self, action: Action) -> Vec<Effect> {
        let mut fx = Vec::new();
        let mut save = true;
        match action {
            Action::Open(p) => {
                self.build = BuildState::Running(format!("opening {}", p.display()));
                if self.session.design.as_deref() != Some(p.as_path()) {
                    // different design: stale paths are meaningless
                    let keep = (
                        self.session.theme,
                        self.session.raw,
                        self.session.show_globals,
                        self.session.follow,
                        self.session.markers,
                        self.session.trace_rows,
                    );
                    let dismissed = std::mem::take(&mut self.session.dismissed);
                    let dismissed_info = std::mem::take(&mut self.session.dismissed_info);
                    self.session = Session {
                        dismissed,
                        dismissed_info,
                        theme: keep.0,
                        raw: keep.1,
                        show_globals: keep.2,
                        follow: keep.3,
                        markers: keep.4,
                        trace_rows: keep.5,
                        ..Session::default()
                    };
                }
                self.session.design = Some(p.clone());
                fx.push(Effect::LoadDesign(p));
            }
            Action::Select(sel) => self.select(sel, &mut fx),
            Action::Reveal(path) => {
                if path.is_empty() {
                    self.set_focus(Vec::new(), &mut fx);
                    self.select(None, &mut fx);
                } else {
                    let parent = path[..path.len() - 1].to_vec();
                    for k in 0..path.len() {
                        self.session.expanded.insert(path[..k].to_vec());
                    }
                    if *self.focus() != parent {
                        self.set_focus(parent, &mut fx);
                    }
                    self.select(Some(path.clone()), &mut fx);
                    fx.push(Effect::FlyTo(path));
                }
            }
            Action::Dive(path) => {
                for k in 0..path.len() {
                    self.session.expanded.insert(path[..k].to_vec());
                }
                self.set_focus(path, &mut fx);
                self.select(None, &mut fx);
            }
            Action::Up => {
                if let Some(old) = self.session.focus.pop() {
                    let was = {
                        let mut w = self.session.focus.clone();
                        w.push(old);
                        w
                    };
                    let f = self.session.focus.clone();
                    self.set_focus(f, &mut fx);
                    self.select(Some(was), &mut fx);
                } else {
                    save = false;
                }
            }
            Action::Breadcrumb(depth) => {
                if depth < self.session.focus.len() {
                    let f = self.session.focus[..depth].to_vec();
                    self.set_focus(f, &mut fx);
                    self.select(None, &mut fx);
                } else {
                    save = false;
                }
            }
            Action::ToggleFollow => self.session.follow = !self.session.follow,
            Action::ToggleMarkers => {
                self.session.markers = !self.session.markers;
                fx.push(Effect::Markers(self.session.markers));
            }
            Action::SetTraceRows(rows) => self.session.trace_rows = rows,
            Action::SwitchRoot(root) => {
                if root == self.session.root {
                    save = false;
                } else {
                    let s = &mut self.session;
                    s.root = root;
                    s.focus.clear();
                    s.selection = None;
                    s.expanded.clear();
                    self.search.results.clear();
                    self.search.sel = 0;
                    fx.push(Effect::SwitchRoot);
                    fx.push(Effect::ShowScene(Vec::new()));
                }
            }
            Action::SetFilter(f) => {
                self.filter = f;
                save = false;
            }
            Action::ToggleExpand(p) => {
                if !self.session.expanded.remove(&p) {
                    self.session.expanded.insert(p);
                }
            }
            Action::ToggleBundle(m, b) => {
                let k = (m, b);
                if !self.session.bundle_expanded.remove(&k) {
                    self.session.bundle_expanded.insert(k);
                }
                fx.push(Effect::Bundles);
            }
            Action::ExpandBundles(v) => {
                let before = self.session.bundle_expanded.len();
                self.session.bundle_expanded.extend(v);
                if self.session.bundle_expanded.len() == before {
                    save = false;
                } else {
                    fx.push(Effect::Bundles);
                }
            }
            Action::CollapseAllBundles => {
                if self.session.bundle_expanded.is_empty() {
                    save = false;
                } else {
                    self.session.bundle_expanded.clear();
                    fx.push(Effect::Bundles);
                }
            }
            Action::SetGroupExpanded { def, id, open } => {
                let set = self.session.groups_expanded.entry(def.clone()).or_default();
                let was = set.contains(&id);
                let now = open.unwrap_or(!was);
                if now {
                    set.insert(id);
                } else {
                    set.remove(&id);
                }
                if set.is_empty() {
                    self.session.groups_expanded.remove(&def);
                }
                if now == was {
                    save = false;
                } else {
                    fx.push(Effect::Groups);
                }
            }
            Action::OpenSearch => {
                self.search.open = true;
                self.search.sel = 0;
                save = false;
                if !self.search.query.is_empty() {
                    fx.push(Effect::Search(self.search.query.clone()));
                }
            }
            Action::CloseSearch => {
                self.search.open = false;
                save = false;
            }
            Action::SetSearchQuery(q) => {
                self.search.query = q.clone();
                self.search.sel = 0;
                if q.is_empty() {
                    self.search.results.clear();
                } else {
                    fx.push(Effect::Search(q));
                }
                save = false;
            }
            Action::SearchResults(q, r) => {
                // drop stale answers
                if q == self.search.query {
                    self.search.results = r;
                    self.search.sel = 0;
                }
                save = false;
            }
            Action::SearchMove(d) => {
                let n = self.search.results.len() as i32;
                if n > 0 {
                    self.search.sel = (self.search.sel as i32 + d).rem_euclid(n) as usize;
                }
                save = false;
            }
            Action::SearchAccept => {
                save = false;
                if let Some(e) = self.search.results.get(self.search.sel).cloned() {
                    self.search.open = false;
                    if let Some(c) = e.component {
                        fx.push(Effect::RevealComponent(c));
                        return fx;
                    }
                    let sub = if e.select {
                        Action::Reveal(e.path.clone())
                    } else if e.net.is_some() && e.path == *self.focus() {
                        // already there: no reload
                        Action::Select(None)
                    } else {
                        Action::Dive(e.path.clone())
                    };
                    fx.extend(self.update(sub));
                    if let Some(n) = e.net {
                        fx.push(Effect::HighlightNet(e.path, n));
                    }
                    save = true;
                }
            }
            Action::SetTheme(t) => {
                self.session.theme = t;
                fx.push(Effect::ApplyTheme(t));
            }
            Action::ToggleRaw => {
                self.session.raw = !self.session.raw;
                fx.push(Effect::SceneOptions {
                    raw: self.session.raw,
                    show_globals: self.session.show_globals,
                });
            }
            Action::ToggleGlobals => {
                self.session.show_globals = !self.session.show_globals;
                fx.push(Effect::SceneOptions {
                    raw: self.session.raw,
                    show_globals: self.session.show_globals,
                });
            }
            Action::ToggleHud => self.session.show_hud = !self.session.show_hud,
            Action::ToggleSuggestions => {
                self.session.suggestions_open = !self.session.suggestions_open
            }
            Action::DismissSuggestion(fp) => {
                self.session.dismissed.insert(fp);
            }
            Action::RestoreSuggestions(fps) => {
                for fp in fps {
                    self.session.dismissed.remove(&fp);
                    self.session.dismissed_info.remove(&fp);
                }
            }
            Action::Copy(s) => {
                fx.push(Effect::CopyText(s));
                save = false;
            }
            Action::BuildProgress(m) => {
                self.build = BuildState::Running(m);
                save = false;
            }
            Action::BuildDone(m) => {
                self.build = BuildState::Ready(m);
                fx.extend(self.sync_effects());
                save = false;
            }
            Action::BuildFailed { message, diags } => {
                self.build = BuildState::Failed { message, diags };
                save = false;
            }
            Action::FocusInvalid(p) => {
                if self.session.focus == p && !p.is_empty() {
                    self.session.selection = None;
                    self.set_focus(Vec::new(), &mut fx);
                }
            }
        }
        if save {
            fx.push(Effect::SaveSession);
        }
        fx
    }
}

/// Default session file: `$XDG_CONFIG_HOME/rtlv/session.json` or `~/.config/rtlv/session.json`.
pub fn default_session_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rtlv").join("session.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> AppState {
        AppState::new(Session::default())
    }

    #[test]
    fn group_expansion_toggles_persists_and_round_trips() {
        let mut s = st();
        let flip = |id: &str| Action::SetGroupExpanded {
            def: "top".into(),
            id: id.into(),
            open: None,
        };
        let fx = s.update(flip("auto:1"));
        assert!(fx.contains(&Effect::Groups) && fx.contains(&Effect::SaveSession));
        assert!(s.session.groups_expanded["top"].contains("auto:1"));
        // already open: nothing to do
        let fx = s.update(Action::SetGroupExpanded {
            def: "top".into(),
            id: "auto:1".into(),
            open: Some(true),
        });
        assert!(fx.is_empty());
        let back = Session::from_json(&s.session.to_json()).unwrap();
        assert_eq!(back.groups_expanded, s.session.groups_expanded);
        s.update(flip("auto:1"));
        assert!(
            s.session.groups_expanded.is_empty(),
            "collapsed is the default"
        );
        // an old session file without the field loads
        assert!(Session::from_json("{\"version\":1}").is_ok());
    }

    #[test]
    fn select_emits_info_and_saves() {
        let mut s = st();
        let fx = s.update(Action::Select(Some(vec![1, 2])));
        assert_eq!(s.selection(), Some(&vec![1, 2]));
        assert!(fx.contains(&Effect::RequestInfo(vec![1, 2])));
        assert!(fx.contains(&Effect::SaveSession));
        let fx = s.update(Action::Select(None));
        assert_eq!(s.selection(), None);
        assert!(!fx.iter().any(|e| matches!(e, Effect::RequestInfo(_))));
    }

    #[test]
    fn reveal_focuses_parent_selects_and_expands_ancestors() {
        let mut s = st();
        let fx = s.update(Action::Reveal(vec![3, 1, 4]));
        assert_eq!(s.focus(), &vec![3, 1]);
        assert_eq!(s.selection(), Some(&vec![3, 1, 4]));
        assert!(s.is_expanded(&vec![]));
        assert!(s.is_expanded(&vec![3]));
        assert!(s.is_expanded(&vec![3, 1]));
        assert!(!s.is_expanded(&vec![3, 1, 4]));
        assert!(fx.contains(&Effect::ShowScene(vec![3, 1])));
        assert!(fx.contains(&Effect::FlyTo(vec![3, 1, 4])));
        // same parent: no scene reload, only fly
        let fx = s.update(Action::Reveal(vec![3, 1, 5]));
        assert!(!fx.iter().any(|e| matches!(e, Effect::ShowScene(_))));
        assert!(fx.contains(&Effect::FlyTo(vec![3, 1, 5])));
        // root reveal
        s.update(Action::Reveal(vec![]));
        assert!(s.focus().is_empty());
        assert_eq!(s.selection(), None);
    }

    #[test]
    fn dive_up_breadcrumb() {
        let mut s = st();
        let fx = s.update(Action::Dive(vec![2, 5, 7]));
        assert_eq!(s.focus(), &vec![2, 5, 7]);
        assert!(fx.contains(&Effect::ShowScene(vec![2, 5, 7])));
        s.update(Action::Up);
        assert_eq!(s.focus(), &vec![2, 5]);
        // Up selects the module we came from
        assert_eq!(s.selection(), Some(&vec![2, 5, 7]));
        s.update(Action::Breadcrumb(0));
        assert!(s.focus().is_empty());
        assert_eq!(s.selection(), None);
        // up at root and breadcrumb at current depth are no-ops
        let fx = s.update(Action::Up);
        assert!(fx.is_empty());
        s.update(Action::Dive(vec![1]));
        assert!(s.update(Action::Breadcrumb(1)).is_empty());
    }

    #[test]
    fn filter_and_matching() {
        let mut s = st();
        let fx = s.update(Action::SetFilter("alu".into()));
        assert_eq!(s.filter, "alu");
        assert!(fx.is_empty(), "filter is not persisted");
        assert!(filter_matches("U_ALU", "alu"));
        assert!(filter_matches("x", ""));
        assert!(!filter_matches("core", "alu"));
    }

    #[test]
    fn expand_toggle() {
        let mut s = st();
        s.update(Action::ToggleExpand(vec![1]));
        assert!(s.is_expanded(&vec![1]));
        s.update(Action::ToggleExpand(vec![1]));
        assert!(!s.is_expanded(&vec![1]));
    }

    fn entry(path: &[u32], select: bool) -> SearchEntry {
        SearchEntry {
            label: "x".into(),
            kind: "inst".into(),
            path: path.to_vec(),
            select,
            net: None,
            component: None,
        }
    }

    #[test]
    fn search_flow_and_jump() {
        let mut s = st();
        s.update(Action::OpenSearch);
        assert!(s.search.open);
        let fx = s.update(Action::SetSearchQuery("alu".into()));
        assert_eq!(fx, vec![Effect::Search("alu".into())]);
        // stale results ignored
        s.update(Action::SearchResults("al".into(), vec![entry(&[9], true)]));
        assert!(s.search.results.is_empty());
        s.update(Action::SearchResults(
            "alu".into(),
            vec![entry(&[1, 2], true), entry(&[4], false)],
        ));
        s.update(Action::SearchMove(1));
        assert_eq!(s.search.sel, 1);
        s.update(Action::SearchMove(1));
        assert_eq!(s.search.sel, 0, "wraps");
        s.update(Action::SearchMove(-1));
        assert_eq!(s.search.sel, 1);
        // port hit: dive into module
        s.update(Action::SearchAccept);
        assert!(!s.search.open);
        assert_eq!(s.focus(), &vec![4]);
        // instance hit: reveal
        s.update(Action::OpenSearch);
        s.update(Action::SearchResults(
            "alu".into(),
            vec![entry(&[1, 2], true)],
        ));
        let fx = s.update(Action::SearchAccept);
        assert_eq!(s.focus(), &vec![1]);
        assert_eq!(s.selection(), Some(&vec![1, 2]));
        assert!(fx.contains(&Effect::FlyTo(vec![1, 2])));
        // accept with no results does nothing
        s.update(Action::OpenSearch);
        s.update(Action::SetSearchQuery(String::new()));
        assert!(s.update(Action::SearchAccept).is_empty());
    }

    #[test]
    fn theme_toggle_and_persist() {
        let mut s = st();
        let fx = s.update(Action::SetTheme(ThemePref::Dark));
        assert!(fx.contains(&Effect::ApplyTheme(ThemePref::Dark)));
        assert!(fx.contains(&Effect::SaveSession));
        assert_eq!(s.session.theme, ThemePref::Dark);
        let back = Session::from_json(&s.session.to_json()).unwrap();
        assert_eq!(back.theme, ThemePref::Dark);
        assert!(ThemePref::System.is_dark(true));
        assert!(!ThemePref::System.is_dark(false));
        assert!(!ThemePref::Light.is_dark(true));
        assert!(ThemePref::Dark.is_dark(false));
    }

    #[test]
    fn bundle_expand_toggle_all_and_persist() {
        let mut s = st();
        let fx = s.update(Action::ToggleBundle("m1".into(), "APB:u0".into()));
        assert!(fx.contains(&Effect::Bundles) && fx.contains(&Effect::SaveSession));
        assert!(
            s.session
                .bundle_expanded
                .contains(&("m1".into(), "APB:u0".into()))
        );
        // remembered through the session file
        let back = Session::from_json(&s.session.to_json()).unwrap();
        assert_eq!(back.bundle_expanded, s.session.bundle_expanded);
        // expand all adds, idempotent adds are no-ops
        let all = vec![
            ("m1".into(), "APB:u0".into()),
            ("m2".into(), "struct:req".into()),
        ];
        let fx = s.update(Action::ExpandBundles(all.clone()));
        assert!(fx.contains(&Effect::Bundles));
        assert_eq!(s.session.bundle_expanded.len(), 2);
        assert!(s.update(Action::ExpandBundles(all)).is_empty());
        let fx = s.update(Action::CollapseAllBundles);
        assert!(fx.contains(&Effect::Bundles));
        assert!(s.session.bundle_expanded.is_empty());
        assert!(s.update(Action::CollapseAllBundles).is_empty());
        s.update(Action::ToggleBundle("m1".into(), "APB:u0".into()));
        s.update(Action::ToggleBundle("m1".into(), "APB:u0".into()));
        assert!(s.session.bundle_expanded.is_empty());
        // older session files without the field still load
        let old = Session::from_json(r#"{"theme":"Dark"}"#).unwrap();
        assert!(old.bundle_expanded.is_empty());
    }

    #[test]
    fn toggles_emit_scene_options() {
        let mut s = st();
        let fx = s.update(Action::ToggleRaw);
        assert!(fx.contains(&Effect::SceneOptions {
            raw: true,
            show_globals: true
        }));
        let fx = s.update(Action::ToggleGlobals);
        assert!(fx.contains(&Effect::SceneOptions {
            raw: true,
            show_globals: false
        }));
    }

    #[test]
    fn session_round_trip_and_file() {
        let mut s = st();
        s.update(Action::Open("/tmp/d".into()));
        s.update(Action::Reveal(vec![1, 2, 3]));
        s.update(Action::SetTheme(ThemePref::Light));
        s.update(Action::ToggleRaw);
        let json = s.session.to_json();
        assert_eq!(Session::from_json(&json).unwrap(), s.session);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/session.json");
        s.session.save(&p).unwrap();
        let (loaded, warn) = Session::load(&p);
        assert!(warn.is_none());
        assert_eq!(loaded, s.session);
    }

    #[test]
    fn bad_and_missing_session_files() {
        let dir = tempfile::tempdir().unwrap();
        let (s, w) = Session::load(&dir.path().join("none.json"));
        assert_eq!(s, Session::default());
        assert!(w.is_none());
        let p = dir.path().join("bad.json");
        std::fs::write(&p, "{ not json").unwrap();
        let (s, w) = Session::load(&p);
        assert_eq!(s, Session::default());
        assert!(w.unwrap().contains("ignored"));
        std::fs::write(&p, r#"{"focus":"wrong type"}"#).unwrap();
        assert_eq!(Session::load(&p).0, Session::default());
        // unknown / missing fields are tolerated
        std::fs::write(&p, r#"{"theme":"Dark","future":1}"#).unwrap();
        assert_eq!(Session::load(&p).0.theme, ThemePref::Dark);
    }

    #[test]
    fn open_other_design_resets_paths_but_keeps_prefs() {
        let mut s = st();
        s.update(Action::Open("/a".into()));
        s.update(Action::Reveal(vec![1, 2]));
        s.update(Action::SetTheme(ThemePref::Dark));
        let fx = s.update(Action::Open("/b".into()));
        assert!(s.focus().is_empty() && s.selection().is_none());
        assert_eq!(s.session.theme, ThemePref::Dark);
        assert!(fx.contains(&Effect::LoadDesign("/b".into())));
        // reopening the same design keeps the restored view
        s.update(Action::Reveal(vec![1, 2]));
        s.update(Action::Open("/b".into()));
        assert_eq!(s.focus(), &vec![1]);
    }

    #[test]
    fn build_lifecycle_and_invalid_focus() {
        let mut s = st();
        s.update(Action::BuildProgress("slang".into()));
        assert_eq!(s.build, BuildState::Running("slang".into()));
        s.session.focus = vec![9, 9];
        s.session.selection = Some(vec![9, 9, 1]);
        let fx = s.update(Action::BuildDone("ok".into()));
        assert!(fx.contains(&Effect::ShowScene(vec![9, 9])));
        assert!(fx.contains(&Effect::RequestInfo(vec![9, 9, 1])));
        s.update(Action::FocusInvalid(vec![9, 9]));
        assert!(s.focus().is_empty() && s.selection().is_none());
        s.update(Action::BuildFailed {
            message: "m".into(),
            diags: vec![],
        });
        assert!(matches!(s.build, BuildState::Failed { .. }));
    }
}
