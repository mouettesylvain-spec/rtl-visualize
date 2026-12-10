//! Testbench view (ADR-0013, doc 06 "Testbench view"): the resolved UVM component tree of the
//! design next to the RTL tops, drawn by `rtlv-scene` like a module; the test picker, the
//! simulator dump overlay (watched), navigation, the component info panel, the jumps between a
//! component's virtual interface and the RTL interface instance, live updates and moved blocks
//! (arrangement keyed by the focus component's path).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use egui::{
    Align2, CornerRadius, FontId, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};
use rtlv_db::{
    ComponentTree, Design, NodeStatus, Presence, TEST_TOP, TbDb, TopologyDump, TreeIssue, TreeNode,
    overlay, resolve_testbench, tree_from_dump,
};
use rtlv_render::{Id, Theme};
use rtlv_scene::{SceneOptions, TbChanges, TbScene, TbSceneBuilder, TbTarget, diff_tree};

use rtlv_cli::uvm::{natural_cmp, sorted_children};

use super::follow::fresh_items;
use super::{App, Cmd, Out};
use crate::canvas::{CanvasBackend, CanvasCmd, CanvasEvent, Target};
use crate::state::{Action, NodePath, SearchEntry, filter_matches};
use crate::theme::{color, semibold};
use crate::widgets::{
    Icon, caption, chip, clipped_text, dim, elide, icon_button, paint_icon, primary_button, row,
    section, strong,
};

const ROW_H: f32 = 27.0;
const INDENT: f32 = 15.0;
/// How often the dump file is looked at.
const POLL: Duration = Duration::from_millis(250);
/// Search hits of the testbench.
const HITS: usize = 30;
/// Hits asked of the scene builder before ranking them (natural order needs them all).
const POOL: usize = 4000;

/// A command of the testbench panels (applied after the frame).
#[derive(Clone, Debug)]
pub(super) enum TbCmd {
    /// Show the testbench view.
    Show,
    /// The test picker.
    Test(String),
    /// Make this component the focus (breadcrumb, dive).
    Focus(String),
    /// Show this component in its parent's view, selected.
    Reveal(String),
    Up,
    /// Dive into the selected component.
    DiveSelected,
    ToggleExpand(String),
    /// Go to the component owning this port.
    Port(String),
    /// Show this RTL instance (dotted path) in the RTL view.
    ShowRtl(String),
    ReloadOverlay,
    RemoveOverlay,
    /// Go to the testbench issue with this index (its component, else its source).
    Issue(usize),
}

/// The simulator dump laid over the tree (`--uvm-topology`), watched.
#[derive(Default)]
struct Overlay {
    path: Option<PathBuf>,
    /// What the file looked like when last read (`None`: missing).
    stamp: Option<Option<(SystemTime, u64)>>,
    dump: Option<Arc<TopologyDump>>,
    error: Option<String>,
    /// Changes reported by the watcher thread.
    changed: Option<Receiver<()>>,
    stop: Option<Arc<AtomicBool>>,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::Relaxed);
        }
    }
}

/// State of the testbench view.
#[derive(Default)]
pub(super) struct Tb {
    /// `--uvm-test`: wins over the session's choice until the picker is used.
    want_test: Option<String>,
    /// `--uvm DIR` for source builds.
    pub uvm: Option<PathBuf>,
    db: Option<Arc<TbDb>>,
    tree: Option<Arc<ComponentTree>>,
    builder: Option<Arc<TbSceneBuilder>>,
    scene: Option<Arc<TbScene>>,
    /// Why there is no tree although there is a testbench.
    error: Option<String>,
    expanded: BTreeSet<String>,
    fresh: HashSet<Id>,
    overlay: Overlay,
    /// A component to fly to once its parent's view is shown.
    fly: Option<String>,
}

fn file_stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// `YYYY-MM-DD HH:MM:SS UTC`.
pub fn utc_time(t: SystemTime) -> String {
    let s = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let (days, rest) = (s.div_euclid(86_400), s.rem_euclid(86_400));
    // civil from days (H. Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Parent path of a component (`None` for the top).
fn parent_of(path: &str) -> Option<&str> {
    path.rsplit_once('.').map(|(p, _)| p)
}

fn drawn(p: Option<Presence>) -> bool {
    p != Some(Presence::Internal)
}

/// The condition of an item. Conditional texts are complete phrases since T38 ("only if
/// cfg.is_active == UVM_ACTIVE", "loop over i, count unknown"): shown as they are.
pub fn status_text(s: &NodeStatus) -> Option<String> {
    match s {
        NodeStatus::Certain => None,
        NodeStatus::Conditional(c) => Some(c.clone()),
        NodeStatus::Unknown(t) => Some(format!("not understood: {t}")),
    }
}

/// What the simulator dump says about an item (not a condition: a line of its own).
pub fn presence_text(p: Option<Presence>) -> Option<&'static str> {
    match p {
        Some(Presence::Confirmed) => Some("created in the simulated run"),
        Some(Presence::StaticOnly) => Some("not created in the simulated run"),
        Some(Presence::RuntimeOnly) => Some("only in the simulated run, not found in the sources"),
        _ => None,
    }
}

impl App {
    // ------------------------------------------------------------ setup

    /// `--uvm DIR`: UVM sources for source builds (default `RTLV_UVM_HOME`).
    pub fn set_uvm(&mut self, dir: Option<PathBuf>) {
        self.tb.uvm = dir;
    }

    /// `--uvm-test NAME`: the test shown (until another is picked).
    pub fn set_uvm_test(&mut self, name: Option<String>) {
        self.tb.want_test = name;
        self.tb_resolve(None);
    }

    /// `--uvm-topology FILE`: a simulator dump laid over the tree, re-read when it changes.
    /// `None` removes it.
    pub fn set_uvm_topology(&mut self, file: Option<PathBuf>) {
        let mut o = Overlay::default();
        o.path = file.clone();
        if let Some(f) = file {
            let (tx, rx) = channel();
            let stop = Arc::new(AtomicBool::new(false));
            let ctx = Arc::new(Mutex::new(self.ctx.clone()));
            let (s, c) = (stop.clone(), ctx);
            let mut seen = file_stamp(&f);
            // a stat every quarter second; the UI only wakes up for a change
            let _ = std::thread::Builder::new()
                .name("rtlv-uvm-dump".into())
                .spawn(move || {
                    while !s.load(Ordering::Relaxed) {
                        std::thread::sleep(POLL);
                        let now = file_stamp(&f);
                        if now != seen {
                            seen = now;
                            if tx.send(()).is_err() {
                                break;
                            }
                            if let Some(c) = c.lock().unwrap().as_ref() {
                                c.request_repaint();
                            }
                        }
                    }
                });
            o.changed = Some(rx);
            o.stop = Some(stop);
        }
        self.tb.overlay = o;
        self.read_overlay();
        self.tb_resolve(None);
    }

    /// Read the dump file again if it changed since it was read (the watcher does this by
    /// itself; public for tests). `true` if it was read.
    pub fn reload_overlay_if_changed(&mut self) -> bool {
        let Some(p) = self.tb.overlay.path.clone() else {
            return false;
        };
        if self.tb.overlay.stamp == Some(file_stamp(&p)) {
            return false;
        }
        self.read_overlay();
        self.tb_resolve(None);
        true
    }

    fn read_overlay(&mut self) {
        let o = &mut self.tb.overlay;
        let Some(p) = o.path.clone() else {
            o.dump = None;
            o.error = None;
            return;
        };
        o.stamp = Some(file_stamp(&p));
        match TopologyDump::read(&p) {
            Ok(d) => {
                o.dump = Some(Arc::new(d));
                o.error = None;
            }
            Err(e) => {
                // the static view stays
                o.dump = None;
                o.error = Some(if p.exists() {
                    format!("{}: {e}", p.display())
                } else {
                    format!("{}: file not found", p.display())
                });
            }
        }
    }

    pub(super) fn poll_overlay(&mut self) {
        let changed = self
            .tb
            .overlay
            .changed
            .as_ref()
            .is_some_and(|rx| rx.try_iter().count() > 0);
        if changed {
            self.reload_overlay_if_changed();
        }
    }

    // ------------------------------------------------------------ queries

    /// There is a component tree to show.
    pub fn has_testbench(&self) -> bool {
        self.tb.tree.is_some()
    }

    /// The testbench view is on screen.
    pub fn testbench_shown(&self) -> bool {
        self.state.session.testbench && self.tb.tree.is_some()
    }

    pub fn tb_tree(&self) -> Option<&Arc<ComponentTree>> {
        self.tb.tree.as_ref()
    }

    pub fn tb_scene(&self) -> Option<&Arc<TbScene>> {
        self.tb.scene.as_ref()
    }

    pub fn tb_focus(&self) -> &str {
        &self.state.session.tb_focus
    }

    pub fn tb_selection(&self) -> Option<&str> {
        self.state.session.tb_selection.as_deref()
    }

    /// Test classes of the testbench.
    pub fn tb_tests(&self) -> Vec<String> {
        self.tb.db.as_ref().map_or_else(Vec::new, |d| {
            d.tests().into_iter().map(str::to_owned).collect()
        })
    }

    /// Items marked as new in the testbench view.
    pub fn tb_fresh(&self) -> &HashSet<Id> {
        &self.tb.fresh
    }

    /// Why the testbench cannot be shown.
    pub fn tb_error(&self) -> Option<&str> {
        self.tb.error.as_deref()
    }

    /// The overlay status line (`None` without `--uvm-topology`).
    pub fn tb_overlay_status(&self) -> Option<(String, bool)> {
        let o = &self.tb.overlay;
        o.path.as_ref()?;
        if let Some(e) = &o.error {
            return Some((
                format!("Simulator dump: {e}. Showing the static view."),
                true,
            ));
        }
        let d = o.dump.as_ref()?;
        let time = o
            .stamp
            .flatten()
            .map_or_else(|| "?".to_owned(), |s| utc_time(s.0));
        let mut s = format!("Simulator dump: test {} · file {time}", d.test);
        let mut warn = false;
        match (&self.tb.db, &self.tb.tree) {
            (Some(_), Some(t)) => {
                let n = t.differences();
                s += &format!(" · {n} difference{}", if n == 1 { "" } else { "s" });
                warn = n > 0;
                if t.test != d.test {
                    s += &format!(" · the dump is of test {}, the view of {}", d.test, t.test);
                    warn = true;
                }
            }
            _ => s += " · no static testbench to compare",
        }
        Some((s, warn))
    }

    /// Components whose virtual interface is the RTL instance `rtl_path`: (component, field).
    pub fn tb_bound(&self, rtl_path: &str) -> Vec<(String, String)> {
        self.tb.tree.as_ref().map_or_else(Vec::new, |t| {
            t.vif_bindings
                .iter()
                .filter(|v| v.rtl_path == rtl_path)
                .map(|v| (v.component.clone(), v.field.clone()))
                .collect()
        })
    }

    // ------------------------------------------------------------ loading

    /// The testbench of a design that was opened or swapped in. `follow`: after a live update
    /// (mark what is new, maybe go to the edited class); `may_move`: the view may move.
    pub(super) fn tb_load(&mut self, design: &Design, update: Option<bool>) {
        self.tb.db = match design.testbench() {
            Ok(d) => d.map(Arc::new),
            Err(e) => {
                self.notice = Some(format!("cannot read the testbench: {e}"));
                None
            }
        };
        self.tb_resolve(update);
    }

    fn pick_test(&mut self) -> Option<String> {
        let db = self.tb.db.clone()?;
        let tests = db.tests();
        let has = |n: &String| tests.contains(&n.as_str());
        if let Some(w) = &self.tb.want_test
            && !has(w)
        {
            self.notice = Some(format!("no test class `{w}` (tests: {})", tests.join(", ")));
        }
        self.tb
            .want_test
            .clone()
            .filter(has)
            .or_else(|| self.state.session.uvm_test.clone().filter(has))
            .or_else(|| db.default_test().map(str::to_owned))
    }

    /// Resolve (and overlay) the tree again. `update`: `Some(may_move)` after a live update.
    pub(super) fn tb_resolve(&mut self, update: Option<bool>) {
        let old = self.tb.tree.clone();
        let old_builder = self.tb.builder.clone();
        let dump = self.tb.overlay.dump.clone();
        let tree = match self.tb.db.clone() {
            Some(db) => match self.pick_test() {
                Some(test) => match resolve_testbench(&db, &test) {
                    Ok(t) => Some(match &dump {
                        Some(d) => overlay(&t, d),
                        None => t,
                    }),
                    Err(e) => {
                        self.tb.error = Some(e.to_string());
                        None
                    }
                },
                None => {
                    self.tb.error = Some("the testbench has no test class".to_owned());
                    None
                }
            },
            None => dump.as_deref().map(tree_from_dump),
        };
        let Some(tree) = tree else {
            self.tb.tree = None;
            self.tb.builder = None;
            self.tb.scene = None;
            self.tb.fresh.clear();
            if self.canvas.is_muted() {
                self.leave_testbench();
            }
            return;
        };
        self.tb.error = None;
        let tree = Arc::new(tree);
        let b = TbSceneBuilder::new(tree.clone(), &SceneOptions::default());
        if let Some(ob) = &old_builder {
            b.set_hints(ob.hints());
        }
        b.set_arrangement(self.layout.arrangement.clone());
        let changes = update
            .and(old.as_ref())
            .map(|o| diff_tree(o, &tree))
            .filter(|c| !c.is_empty());
        if old.is_none() {
            self.tb.expanded.insert(TEST_TOP.to_owned());
        }
        self.tb.tree = Some(tree.clone());
        self.tb.builder = Some(Arc::new(b));
        self.fix_tb_paths();
        let may_move = update == Some(true);
        if let Some(ch) = &changes
            && may_move
            && self.state.session.follow
            && self.testbench_shown()
            && let Some(p) = follow_target(&tree, ch)
            && p != self.state.session.tb_focus
        {
            self.expand_to(&p);
            let s = &mut self.state.session;
            s.tb_focus = p;
            s.tb_selection = None;
        }
        if self.testbench_shown() {
            self.canvas.mute(true);
            self.tb_show(changes.as_ref(), update.is_some(), may_move);
        } else if self.state.session.testbench && update.is_none() {
            // restored from the session
            self.show_testbench();
        }
    }

    /// Focus and selection that the tree no longer has fall back to what is left.
    fn fix_tb_paths(&mut self) {
        let Some(t) = self.tb.tree.clone() else {
            return;
        };
        let shown = |p: &str| t.node(p).is_some_and(|n| drawn(n.presence));
        let s = &mut self.state.session;
        let mut f = s.tb_focus.clone();
        while !f.is_empty() && !shown(&f) {
            f = parent_of(&f).unwrap_or("").to_owned();
        }
        if f.is_empty() {
            f = t.nodes.first().map(|n| n.path.clone()).unwrap_or_default();
        }
        s.tb_focus = f;
        if s.tb_selection.as_deref().is_some_and(|p| !shown(p)) {
            s.tb_selection = None;
        }
    }

    fn expand_to(&mut self, path: &str) {
        let mut p = path;
        while let Some(q) = parent_of(p) {
            self.tb.expanded.insert(q.to_owned());
            p = q;
        }
    }

    // ------------------------------------------------------------ view

    /// Show the testbench view (its focus component).
    pub fn show_testbench(&mut self) {
        if self.tb.tree.is_none() {
            return;
        }
        let was = self.canvas.is_muted();
        self.state.session.testbench = true;
        self.canvas.mute(true);
        if !was {
            self.close_trace();
            self.clear_signal_selection();
            self.dialog = None;
        }
        self.fix_tb_paths();
        let f = self.state.session.tb_focus.clone();
        self.expand_to(&format!("{f}.x"));
        self.tb.scene = None;
        self.tb_show(None, false, false);
        self.save_session();
    }

    /// Back to the RTL view.
    pub fn leave_testbench(&mut self) {
        self.state.session.testbench = false;
        if !self.canvas.is_muted() {
            return;
        }
        self.canvas.mute(false);
        self.tb.scene = None;
        self.tb.fresh.clear();
        self.tb.fly = None;
        let focus = self.state.focus().clone();
        match self.cache.scene.clone() {
            Some((p, sc)) if p == focus => {
                self.cache.scene = None;
                self.show_scene(p, sc, HashSet::new());
            }
            _ => {
                if self.service.is_some() {
                    self.send(crate::pipeline::Req::Scene(focus));
                }
            }
        }
        self.save_session();
    }

    pub(super) fn save_session(&self) {
        if let Some(p) = &self.session_path {
            let _ = self.state.session.save(p);
        }
    }

    /// Put the focus component's scene on the canvas. `changes`: what a live update brought
    /// (marked as new); `update`: a new version of what is shown (the camera stays).
    fn tb_show(&mut self, changes: Option<&TbChanges>, update: bool, may_move: bool) {
        let Some(b) = self.tb.builder.clone() else {
            return;
        };
        let focus = self.state.session.tb_focus.clone();
        let sc = match b.build_scene(&focus) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                self.notice = Some(e.to_string());
                return;
            }
        };
        let marks = changes.and_then(|c| sc.mark_changes(c));
        let items: Vec<Id> = marks.as_ref().map(fresh_items).unwrap_or_default();
        let frame = marks
            .as_ref()
            .filter(|_| may_move && !items.is_empty())
            .map(|m| Target {
                items: items.clone(),
                around: m.bounds,
            });
        let same = self.tb.scene.as_ref().is_some_and(|o| o.path == sc.path);
        let enterable: HashSet<Id> = sc
            .box_ids()
            .into_iter()
            .filter(|id| {
                sc.component_of(*id)
                    .and_then(|p| sc.tree.node_index(p))
                    .is_some_and(|i| {
                        sc.tree
                            .children(i)
                            .any(|c| drawn(sc.tree.nodes[c].presence))
                    })
            })
            .collect();
        let c = self.canvas.tb();
        if update && same {
            c.update_scene(sc.clone().into(), frame.as_ref());
        } else {
            c.set_scene(sc.clone().into());
        }
        c.set_enterable(enterable);
        c.set_highlight(HashSet::new());
        c.set_marked(HashSet::new());
        if changes.is_some() || !same {
            self.tb.fresh = items.into_iter().collect();
            c.mark_new(self.tb.fresh.clone());
        }
        self.tb.scene = Some(sc);
        self.tb_sync_selection();
        self.tb_try_fly();
    }

    fn tb_sync_selection(&mut self) {
        let id = self
            .tb
            .scene
            .as_ref()
            .and_then(|sc| sc.component_id(self.state.session.tb_selection.as_deref()?));
        self.canvas.tb().set_selection(id);
    }

    fn tb_try_fly(&mut self) {
        let Some(p) = self.tb.fly.clone() else {
            return;
        };
        let Some(sc) = self.tb.scene.clone() else {
            return;
        };
        if parent_of(&p) == Some(sc.path.as_str()) {
            self.tb.fly = None;
            // within its scene at a readable zoom: the whole scene when that is readable (no
            // cropped title), never a close-up of the box (T37 review)
            if let Some(id) = sc.component_id(&p) {
                self.canvas.tb().reveal(id);
            }
        }
    }

    /// Make `path` the focus component.
    pub fn tb_dive(&mut self, path: &str) {
        self.touched();
        if !self.testbench_shown() {
            self.state.session.tb_focus = path.to_owned();
            self.state.session.tb_selection = None;
            self.show_testbench();
            return;
        }
        self.expand_to(&format!("{path}.x"));
        let s = &mut self.state.session;
        s.tb_focus = path.to_owned();
        s.tb_selection = None;
        self.fix_tb_paths();
        self.tb_show(None, false, false);
        self.save_session();
    }

    /// Up to the parent component; the one we came from is selected.
    pub fn tb_up(&mut self) {
        let f = self.state.session.tb_focus.clone();
        let Some(p) = parent_of(&f) else {
            return;
        };
        self.touched();
        let s = &mut self.state.session;
        s.tb_focus = p.to_owned();
        s.tb_selection = Some(f);
        self.tb_show(None, false, false);
        self.save_session();
    }

    /// Select a component of the view (`None`: nothing).
    pub fn tb_select(&mut self, sel: Option<String>) {
        self.state.session.tb_selection = sel;
        self.tb_sync_selection();
        self.save_session();
    }

    /// Show `path` in its parent's view, selected, and fly there (tree click, search, jumps).
    pub fn tb_reveal(&mut self, path: &str) {
        let Some(t) = self.tb.tree.clone() else {
            return;
        };
        if t.node(path).is_none() {
            self.notice = Some(format!("no component {path} in the testbench"));
            return;
        }
        self.touched();
        let parent = parent_of(path).unwrap_or(path).to_owned();
        self.expand_to(path);
        let was_shown = self.testbench_shown();
        let s = &mut self.state.session;
        let moved = s.tb_focus != parent;
        s.tb_focus = parent;
        s.tb_selection = (parent_of(path).is_some()).then(|| path.to_owned());
        self.tb.fly = self.state.session.tb_selection.clone();
        if !was_shown {
            self.show_testbench();
        } else if moved {
            self.tb_show(None, false, false);
            self.save_session();
        } else {
            self.tb_sync_selection();
            self.tb_try_fly();
            self.save_session();
        }
    }

    /// The test picker.
    pub fn choose_test(&mut self, name: &str) {
        self.touched();
        self.state.session.uvm_test = Some(name.to_owned());
        self.tb.want_test = None;
        self.tb.scene = None;
        self.tb_resolve(None);
        if self.testbench_shown() {
            self.tb.scene = None;
            self.tb_show(None, false, false);
        } else {
            self.show_testbench();
        }
        self.save_session();
    }

    /// Show an RTL instance (dotted path) in the RTL view, selected.
    pub fn show_rtl_instance(&mut self, rtl: &str) {
        let Some(d) = self.design().cloned() else {
            return;
        };
        let r = match d.resolve(rtl) {
            Ok(r) => r,
            Err(e) => {
                self.notice = Some(format!("cannot show {rtl}: {e}"));
                return;
            }
        };
        let root = d.roots().iter().position(|x| x.1 == r.hier.root);
        let path: NodePath = r.hier.insts.iter().map(|i| i.0).collect();
        self.leave_testbench();
        if let Some(root) = root
            && root != self.state.session.root
        {
            self.dispatch(Action::SwitchRoot(root));
        }
        self.dispatch(Action::Reveal(path));
    }

    pub(super) fn tb_cmd(&mut self, c: TbCmd) {
        match c {
            TbCmd::Show => {
                if self.testbench_shown() {
                    let top = self
                        .tb
                        .tree
                        .as_ref()
                        .and_then(|t| t.nodes.first())
                        .map(|n| n.path.clone())
                        .unwrap_or_default();
                    self.tb_dive(&top);
                } else {
                    self.show_testbench();
                }
            }
            TbCmd::Test(t) => self.choose_test(&t),
            TbCmd::Focus(p) => self.tb_dive(&p),
            TbCmd::Reveal(p) => self.tb_reveal(&p),
            TbCmd::Up => self.tb_up(),
            TbCmd::DiveSelected => {
                if let Some(s) = self.state.session.tb_selection.clone() {
                    self.tb_dive(&s);
                }
            }
            TbCmd::ToggleExpand(p) => {
                if !self.tb.expanded.remove(&p) {
                    self.tb.expanded.insert(p);
                }
            }
            TbCmd::Port(p) => {
                let owner = self.tb.tree.as_ref().and_then(|t| {
                    let mut q = p.as_str();
                    while let Some(up) = parent_of(q) {
                        if t.node(up).is_some() {
                            return Some(up.to_owned());
                        }
                        q = up;
                    }
                    None
                });
                if let Some(o) = owner {
                    self.tb_reveal(&o);
                }
            }
            TbCmd::ShowRtl(p) => self.show_rtl_instance(&p),
            TbCmd::ReloadOverlay => {
                self.read_overlay();
                self.tb_resolve(None);
            }
            TbCmd::RemoveOverlay => self.set_uvm_topology(None),
            TbCmd::Issue(i) => self.tb_go_to_issue(i),
        }
    }

    /// Go to issue `i` of the tree: show its component (the nearest one the tree has), or open
    /// its source when it belongs to no component.
    pub fn tb_go_to_issue(&mut self, i: usize) {
        let Some(t) = self.tb.tree.clone() else {
            return;
        };
        let Some(issue) = t.issues.get(i) else {
            return;
        };
        let mut p = issue.component.as_str();
        while !p.is_empty() && t.node(p).is_none_or(|n| !drawn(n.presence)) {
            p = parent_of(p).unwrap_or("");
        }
        if !p.is_empty() {
            self.tb_reveal(p);
        } else if let Some(l) = &issue.loc {
            self.open_in_editor(&l.file.clone(), l.line, l.col);
        } else {
            self.notice = Some(format!("{}: no component or source to go to", issue.text));
        }
    }

    /// An interaction with the testbench scene.
    pub(super) fn tb_canvas_event(&mut self, ev: CanvasEvent) {
        let Some(sc) = self.tb.scene.clone() else {
            return;
        };
        let focus = sc.path.clone();
        let comp = |id: Id| sc.component_of(id).map(str::to_owned);
        match ev {
            CanvasEvent::Click(id) => match sc.target(id) {
                Some(TbTarget::Component { path }) if *path != focus => {
                    self.tb_select(Some(path.clone()))
                }
                Some(TbTarget::Pin { component, .. }) => self.tb_select(Some(component.clone())),
                _ => self.tb_select(None),
            },
            CanvasEvent::DoubleClick(id) => match comp(id).filter(|p| *p != focus) {
                Some(p) => self.tb_dive(&p),
                None => self.canvas.tb().command(CanvasCmd::Fit),
            },
            CanvasEvent::ZoomInto(id) => {
                if let Some(p) = comp(id).filter(|p| *p != focus) {
                    self.tb_dive(&p);
                }
            }
            CanvasEvent::ZoomOut => self.tb_up(),
            CanvasEvent::Background => self.tb_select(None),
            CanvasEvent::Moved { def_name, key, pos } => self.item_moved(&def_name, &key, pos),
            CanvasEvent::Toggle(_) | CanvasEvent::BoxSelect(_) | CanvasEvent::Context(_) => {}
        }
    }

    /// New user positions: the scenes of the testbench use them too.
    pub(super) fn tb_arrangement(&mut self) {
        let Some(b) = &self.tb.builder else {
            return;
        };
        b.set_arrangement(self.layout.arrangement.clone());
        if self.testbench_shown() {
            self.tb_show(None, true, false);
        }
    }

    /// "Reset layout" of the component on screen also forgets its kept order.
    pub(super) fn tb_forget_order(&mut self) -> bool {
        let f = self.state.session.tb_focus.clone();
        self.tb.builder.as_ref().is_some_and(|b| b.clear_hint(&f))
    }

    /// Item of the testbench view by name: a child (`master`), a full path, a pin
    /// (`master.mon.ap`, `sb.item_imp`) or a boundary tag.
    pub fn tb_find_item(&self, name: &str) -> Option<Id> {
        let sc = self.tb.scene.as_ref()?;
        if let Some(id) = sc
            .component_id(name)
            .or_else(|| sc.component_id(&format!("{}.{name}", sc.path)))
        {
            return Some(id);
        }
        let ids = (1..sc.render_scene.items.len() as u32).map(Id);
        let mut found = None;
        for id in ids {
            match sc.target(id) {
                Some(TbTarget::Pin {
                    component, label, ..
                }) => {
                    let child = component.rsplit('.').next().unwrap_or("");
                    if format!("{child}.{label}") == name {
                        return Some(id);
                    }
                }
                Some(TbTarget::Tag { label, .. }) if label == name => found = Some(id),
                _ => {}
            }
        }
        found
    }

    /// Testbench hits for the search palette.
    pub(super) fn tb_hits(&self, q: &str) -> Vec<SearchEntry> {
        let Some(b) = &self.tb.builder else {
            return Vec::new();
        };
        let mut hits = b.search(q, POOL);
        rank_hits(&mut hits, q);
        hits.truncate(HITS);
        hits.into_iter()
            .map(|p| SearchEntry {
                label: p.clone(),
                kind: "component".to_owned(),
                path: NodePath::new(),
                select: true,
                net: None,
                component: Some(p),
            })
            .collect()
    }

    // ------------------------------------------------------------ drawing

    /// The "Testbench" part of the hierarchy panel.
    pub(super) fn tb_tree_section(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        if self.tb.tree.is_none() && self.tb.error.is_none() {
            return;
        }
        ui.add_space(10.0);
        caption(ui, t, "Testbench");
        let tests = self.tb_tests();
        let current = self.tb.tree.as_ref().map(|t| t.test.clone());
        if tests.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Test").size(12.0).color(dim(t)));
                let r = egui::ComboBox::from_id_salt("uvm_test")
                    .selected_text(current.clone().unwrap_or_default())
                    .width(ui.available_width() - 8.0)
                    .show_ui(ui, |ui| {
                        for name in &tests {
                            let on = current.as_deref() == Some(name.as_str());
                            let r = ui.selectable_label(on, name);
                            r.widget_info(|| {
                                WidgetInfo::labeled(
                                    WidgetType::Button,
                                    true,
                                    format!("test {name}"),
                                )
                            });
                            if r.clicked() && !on {
                                out.cmds.push(Cmd::Tb(TbCmd::Test(name.clone())));
                            }
                        }
                    });
                r.response
                    .widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, true, "test picker"));
            });
        }
        if let Some(e) = &self.tb.error {
            ui.add(
                egui::Label::new(
                    RichText::new(e)
                        .size(12.0)
                        .color(ui.visuals().warn_fg_color),
                )
                .wrap(),
            );
        }
        let Some(tree) = &self.tb.tree else {
            return;
        };
        let shown = self.testbench_shown();
        // the root row
        let label = format!("Testbench: {}", tree.test);
        let sel = shown
            && self.state.session.tb_selection.is_none()
            && tree.nodes.first().map(|n| &n.path) == Some(&self.state.session.tb_focus);
        let (rect, resp) = row(ui, t, ROW_H, sel, label.clone());
        let x = rect.left() + 6.0;
        let m = Rect::from_center_size(pos2(x + 25.0, rect.center().y), vec2(9.0, 9.0));
        let accent = color(t.tb_kind[0]);
        if shown {
            ui.painter().circle_filled(m.center(), 4.5, accent);
        } else {
            ui.painter()
                .circle_stroke(m.center(), 4.5, Stroke::new(1.4, accent));
        }
        clipped_text(
            ui,
            pos2(x + 36.0, rect.center().y),
            Align2::LEFT_CENTER,
            &label,
            if shown {
                FontId::new(13.5, semibold(ui.ctx()))
            } else {
                FontId::proportional(13.5)
            },
            color(t.text),
            rect.right() - x - 42.0,
        );
        if resp.clicked() {
            out.cmds.push(Cmd::Tb(TbCmd::Show));
        }
        if !tree.nodes.is_empty() {
            self.tb_tree_node(ui, tree, 0, 1, out);
        }
    }

    fn tb_subtree_matches(&self, tree: &ComponentTree, i: usize) -> bool {
        tree.children(i).any(|c| {
            drawn(tree.nodes[c].presence)
                && (filter_matches(&tree.nodes[c].name, &self.state.filter)
                    || self.tb_subtree_matches(tree, c))
        })
    }

    fn tb_tree_node(
        &self,
        ui: &mut Ui,
        tree: &ComponentTree,
        i: usize,
        depth: usize,
        out: &mut Out,
    ) {
        let t = &self.theme;
        let n = &tree.nodes[i];
        let filtering = !self.state.filter.is_empty();
        if filtering
            && !filter_matches(&n.name, &self.state.filter)
            && !self.tb_subtree_matches(tree, i)
        {
            return;
        }
        // natural order: agt_2 before agt_10
        let kids: Vec<usize> = sorted_children(tree, i)
            .into_iter()
            .filter(|&c| drawn(tree.nodes[c].presence))
            .collect();
        let shown = self.testbench_shown();
        let expanded =
            self.tb.expanded.contains(&n.path) || (filtering && self.tb_subtree_matches(tree, i));
        let selected = shown && self.state.session.tb_selection.as_deref() == Some(n.path.as_str());
        let is_focus = shown && self.state.session.tb_focus == n.path;
        let (rect, resp) = row(ui, t, ROW_H, selected, format!("component {}", n.name));
        let x = rect.left() + 6.0 + depth as f32 * INDENT;
        let mut toggled = false;
        if !kids.is_empty() {
            let hit = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(20.0, ROW_H));
            let r = ui.interact(hit, resp.id.with("arrow"), Sense::click());
            let icon = if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let c = if r.hovered() { color(t.text) } else { dim(t) };
            paint_icon(ui.painter(), hit, icon, c);
            r.widget_info(|| {
                WidgetInfo::labeled(
                    WidgetType::Button,
                    true,
                    format!("toggle component {}", n.name),
                )
            });
            if r.clicked() {
                toggled = true;
                out.cmds.push(Cmd::Tb(TbCmd::ToggleExpand(n.path.clone())));
            }
        }
        let kc = color(t.tb_kind[rtlv_scene::tb_kind_index(n.kind) as usize % t.tb_kind.len()]);
        let m = Rect::from_center_size(pos2(x + 25.0, rect.center().y), vec2(8.0, 8.0));
        if is_focus {
            ui.painter().rect_filled(m, CornerRadius::same(4), kc);
        } else {
            ui.painter().rect_stroke(
                m,
                CornerRadius::same(4),
                Stroke::new(1.4, kc),
                StrokeKind::Inside,
            );
        }
        let faded = n.presence == Some(Presence::StaticOnly);
        let font = if is_focus {
            FontId::new(13.5, semibold(ui.ctx()))
        } else {
            FontId::proportional(13.5)
        };
        let room = rect.right() - x - 42.0;
        let used = clipped_text(
            ui,
            pos2(x + 36.0, rect.center().y),
            Align2::LEFT_CENTER,
            &n.name,
            font,
            if faded { dim(t) } else { color(t.text) },
            room,
        );
        let used = used + 8.0;
        if room - used > 30.0 {
            let mut extra = n.kind.badge().to_owned();
            if n.presence == Some(Presence::RuntimeOnly) {
                extra += " · sim";
            }
            clipped_text(
                ui,
                pos2(x + 36.0 + used, rect.center().y),
                Align2::LEFT_CENTER,
                &extra,
                FontId::proportional(10.5),
                kc,
                room - used,
            );
        }
        if !toggled {
            if resp.double_clicked() {
                out.cmds.push(Cmd::Tb(TbCmd::Focus(n.path.clone())));
            } else if resp.clicked() {
                out.cmds.push(Cmd::Tb(TbCmd::Reveal(n.path.clone())));
            }
        }
        if expanded {
            for c in kids {
                self.tb_tree_node(ui, tree, c, depth + 1, out);
            }
        }
    }

    /// Breadcrumb from `uvm_test_top` (replaces the RTL one while the testbench is shown).
    pub(super) fn tb_breadcrumbs(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        let focus = self.state.session.tb_focus.clone();
        let up = parent_of(&focus).is_some();
        if icon_button(ui, t, Icon::Up, "Up", 28.0, up).clicked() {
            out.cmds.push(Cmd::Tb(TbCmd::Up));
        }
        ui.add_space(2.0);
        ui.spacing_mut().item_spacing.x = 2.0;
        let segs: Vec<&str> = focus.split('.').collect();
        for (k, name) in segs.iter().enumerate() {
            if k > 0 {
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 20.0), Sense::hover());
                paint_icon(ui.painter(), r, Icon::ChevronRight, dim(t));
            }
            let last = k + 1 == segs.len();
            let text = if last {
                strong(ui, *name, 13.5)
            } else {
                RichText::new(*name).color(dim(t))
            };
            let r = ui.add(
                egui::Button::new(text)
                    .fill(if last {
                        color(t.surface_alt)
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .sense(if last { Sense::hover() } else { Sense::click() }),
            );
            r.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, !last, format!("breadcrumb {name}"))
            });
            if r.clicked() {
                out.cmds.push(Cmd::Tb(TbCmd::Focus(segs[..=k].join("."))));
            }
        }
        if self.state.session.tb_selection.is_some() {
            ui.add_space(10.0);
            if primary_button(ui, t, "Dive", true).clicked() {
                out.cmds.push(Cmd::Tb(TbCmd::DiveSelected));
            }
        }
    }

    /// The overlay status strip.
    pub(super) fn tb_strip(&self, ctx: &egui::Context, out: &mut Out) {
        let Some((text, warn)) = self.tb_overlay_status() else {
            return;
        };
        let t = &self.theme;
        egui::TopBottomPanel::bottom("tb_overlay")
            .frame(
                Frame::new()
                    .fill(color(t.surface))
                    .inner_margin(Margin::symmetric(14, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let c = if warn {
                        ui.visuals().warn_fg_color
                    } else {
                        color(t.text)
                    };
                    let r = ui.label(RichText::new(&text).size(11.5).color(c));
                    r.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &text));
                    for (label, cmd) in [
                        ("Reload dump", TbCmd::ReloadOverlay),
                        ("Remove dump", TbCmd::RemoveOverlay),
                    ] {
                        let b = ui.add(egui::Button::new(RichText::new(label).size(11.5)).small());
                        b.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
                        if b.clicked() {
                            out.cmds.push(Cmd::Tb(cmd));
                        }
                    }
                });
            });
    }

    /// Tooltip of the testbench item under the pointer (condition, overlay state).
    pub(super) fn tb_tooltip(&self, ui: &Ui) {
        let Some(sc) = &self.tb.scene else {
            return;
        };
        let Some(text) = self.canvas.hovered().and_then(|id| sc.hover_text(id)) else {
            return;
        };
        egui::show_tooltip_at_pointer(ui.ctx(), ui.layer_id(), egui::Id::new("tb_tooltip"), |ui| {
            ui.label(&text);
        });
    }

    /// The right panel of the testbench view: the component info or the testbench issues
    /// (`ComponentTree.issues`: resolution issues and the TbDb diagnostics).
    pub(super) fn tb_right_panel(&self, ui: &mut Ui, out: &mut Out) {
        let Some(tree) = &self.tb.tree else {
            return;
        };
        let open = self.issues.open;
        let n = tree.issues.len();
        ui.horizontal(|ui| {
            if ui.selectable_label(!open, "Component").clicked() {
                out.cmds.push(Cmd::ShowIssues(false));
            }
            let label = if n > 0 {
                format!("Issues ({n})")
            } else {
                "Issues".to_owned()
            };
            let r = ui
                .selectable_label(open, label)
                .on_hover_text("What of the testbench could not be understood");
            if r.clicked() {
                out.cmds.push(Cmd::ShowIssues(true));
            }
        });
        if open {
            self.tb_issues_panel(ui, tree, out);
        } else {
            self.tb_info_panel(ui, out);
        }
    }

    fn tb_issues_panel(&self, ui: &mut Ui, tree: &ComponentTree, out: &mut Out) {
        let t = &self.theme;
        let note = |ui: &mut Ui, s: &str| {
            ui.add(egui::Label::new(RichText::new(s).size(12.0).color(dim(t))).wrap());
        };
        let n = tree.issues.len();
        ui.label(
            RichText::new(format!("{n} issue{}", if n == 1 { "" } else { "s" }))
                .size(12.5)
                .color(color(t.text)),
        );
        if n == 0 {
            note(ui, "Everything in the testbench was understood.");
            return;
        }
        note(
            ui,
            "Parts of the testbench the static view could not follow: what they create or \
             connect may be missing from the view.",
        );
        let selected = self.state.session.tb_selection.as_deref();
        egui::ScrollArea::vertical()
            .id_salt("tb_issues")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (k, i) in tree.issues.iter().enumerate() {
                    let on = !i.component.is_empty() && selected == Some(i.component.as_str());
                    tb_issue_row(ui, t, k, i, on, out);
                }
            });
    }

    /// Info panel of the selected (else the focus) component.
    pub(super) fn tb_info_panel(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        let Some(tree) = &self.tb.tree else {
            return;
        };
        let path = self
            .state
            .session
            .tb_selection
            .clone()
            .unwrap_or_else(|| self.state.session.tb_focus.clone());
        let Some(n) = tree.node(&path) else {
            ui.label(RichText::new("nothing selected").color(dim(t)));
            return;
        };
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| self.tb_info(ui, tree, n, out));
    }

    fn tb_info(&self, ui: &mut Ui, tree: &ComponentTree, n: &TreeNode, out: &mut Out) {
        let t = &self.theme;
        let line = |ui: &mut Ui, s: String| {
            ui.add(egui::Label::new(RichText::new(s).size(12.0).color(dim(t))).wrap());
        };
        let rt = strong(ui, elide(&n.name, 60), 19.0);
        ui.add(egui::Label::new(rt).wrap());
        let kc = t.tb_kind[rtlv_scene::tb_kind_index(n.kind) as usize % t.tb_kind.len()];
        ui.horizontal_wrapped(|ui| {
            chip(ui, t, n.kind.badge(), kc);
            match n.presence {
                Some(Presence::StaticOnly) => {
                    chip(ui, t, "static only", t.accent[4]);
                }
                Some(Presence::RuntimeOnly) => {
                    chip(ui, t, "sim only", t.accent[4]);
                }
                Some(Presence::Confirmed) => {
                    chip(ui, t, "confirmed", t.accent[1]);
                }
                _ => {}
            }
        });
        line(ui, format!("path: {}", n.path));
        section(ui, t, "Class", |ui| {
            let r = ui.label(RichText::new(&n.class).monospace());
            r.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Label, true, format!("class {}", n.class))
            });
            if !n.declared_class.is_empty() && n.declared_class != n.class {
                line(ui, format!("declared: {}", n.declared_class));
            }
            if !n.base_chain.is_empty() {
                line(ui, format!("bases: {}", n.base_chain.join(" \u{2192} ")));
            }
            if let Some(o) = &n.override_info {
                let where_ = o.inst_pattern.as_ref().map_or_else(
                    || "type override".to_owned(),
                    |p| format!("instance override at {p}"),
                );
                line(
                    ui,
                    format!(
                        "override: {} \u{2192} {} ({where_}, set by {})",
                        o.from, o.to, o.set_by
                    ),
                );
                if let Some(l) = &o.loc
                    && ui.small_button("Open override in editor").clicked()
                {
                    out.cmds
                        .push(Cmd::OpenSource(l.file.clone(), l.line, l.col));
                }
            }
        });
        // what the simulator dump says: not a condition, a section of its own
        if let Some(p) = presence_text(n.presence) {
            section(ui, t, "Simulator run", |ui| {
                let r = ui
                    .add(egui::Label::new(RichText::new(p).size(12.0).color(color(t.text))).wrap());
                r.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Label, true, format!("simulator run: {p}"))
                });
                if let Some(rc) = &n.runtime_class {
                    line(ui, format!("class in the run: {rc}"));
                }
            });
        }
        let cond = status_text(&n.status);
        if cond.is_some() || n.unknown_count {
            section(ui, t, "Condition", |ui| {
                if let Some(c) = cond {
                    let r = ui.add(
                        egui::Label::new(RichText::new(&c).size(12.0).color(color(t.text))).wrap(),
                    );
                    r.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Label, true, format!("condition: {c}"))
                    });
                }
                if n.unknown_count {
                    line(ui, "created in a loop whose count is not known".to_owned());
                }
            });
        }
        if let Some(l) = &n.loc {
            let loc = format!("{}:{}", l.file, l.line);
            section(ui, t, "Source", |ui| {
                line(ui, loc.clone());
                ui.horizontal_wrapped(|ui| {
                    let b = ui.add(egui::Button::new("Open in editor").small());
                    b.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, true, "Open source in editor")
                    });
                    if b.clicked() {
                        out.cmds
                            .push(Cmd::OpenSource(l.file.clone(), l.line, l.col));
                    }
                    let b = ui.add(egui::Button::new("Copy location").small());
                    if b.clicked() {
                        out.actions.push(Action::Copy(loc.clone()));
                    }
                });
            });
        }
        let ports: Vec<_> = n.ports.iter().filter(|p| drawn(p.presence)).collect();
        if !ports.is_empty() {
            section(ui, t, &format!("Ports ({})", ports.len()), |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for p in ports {
                    let full = format!("{}.{}", n.path, p.name);
                    let mut head = format!("{}  {:?} {:?}", p.name, p.family, p.role);
                    if !p.item_type.is_empty() {
                        head += &format!(" #({})", p.item_type);
                    }
                    if let Some(s) = presence_text(p.presence)
                        .filter(|_| p.presence != Some(Presence::Confirmed))
                    {
                        head += &format!("  ({s})");
                    }
                    ui.add(egui::Label::new(RichText::new(head).monospace().size(12.0)).wrap());
                    for e in tree.edges.iter().filter(|e| drawn(e.presence)) {
                        let other = if e.port == full {
                            &e.provider
                        } else if e.provider == full {
                            &e.port
                        } else {
                            continue;
                        };
                        let rel = relative(&n.path, other);
                        let arrow = if e.port == full {
                            "\u{2192}"
                        } else {
                            "\u{2190}"
                        };
                        let mut text = format!("{arrow} {rel}");
                        if let Some(s) = status_text(&e.status) {
                            text += &format!("  ({s})");
                        }
                        if let Some(s) = presence_text(e.presence)
                            .filter(|_| e.presence != Some(Presence::Confirmed))
                        {
                            text += &format!("  ({s})");
                        }
                        // long lines wrap inside the panel (no clipping at its edge)
                        ui.indent(("conn", &e.port, &e.provider), |ui| {
                            let b = ui.add(
                                egui::Button::new(RichText::new(&text).size(12.0))
                                    .small()
                                    .wrap(),
                            );
                            b.widget_info(|| {
                                WidgetInfo::labeled(
                                    WidgetType::Button,
                                    true,
                                    format!("go to {other}"),
                                )
                            });
                            if b.on_hover_text(other).clicked() {
                                out.cmds.push(Cmd::Tb(TbCmd::Port(other.clone())));
                            }
                        });
                    }
                }
            });
        }
        let vifs: Vec<_> = tree
            .vif_bindings
            .iter()
            .filter(|v| v.component == n.path)
            .collect();
        if !vifs.is_empty() {
            section(ui, t, "Virtual interface", |ui| {
                for v in vifs {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("{} = {}", v.field, v.rtl_path)).monospace(),
                        );
                        let b = ui.add(egui::Button::new("Show in RTL").small());
                        b.widget_info(|| {
                            WidgetInfo::labeled(
                                WidgetType::Button,
                                true,
                                format!("Show {} in RTL", v.rtl_path),
                            )
                        });
                        if b.clicked() {
                            out.cmds.push(Cmd::Tb(TbCmd::ShowRtl(v.rtl_path.clone())));
                        }
                    });
                }
            });
        }
        let idx = tree.node_index(&n.path);
        let kids = idx.map_or(0, |i| {
            tree.children(i)
                .filter(|&c| drawn(tree.nodes[c].presence))
                .count()
        });
        let issues: Vec<_> = tree
            .issues
            .iter()
            .filter(|i| i.component == n.path)
            .collect();
        section(ui, t, "Component", |ui| {
            line(ui, format!("children: {kids}"));
            line(ui, format!("test: {}", tree.test));
            for i in issues {
                ui.add(
                    egui::Label::new(
                        RichText::new(&i.text)
                            .size(12.0)
                            .color(ui.visuals().warn_fg_color),
                    )
                    .wrap(),
                );
            }
        });
    }

    /// In the RTL info panel: the components bound to this interface instance.
    pub(super) fn tb_bound_section(&self, ui: &mut Ui, out: &mut Out, rtl_path: &str) {
        let bound = self.tb_bound(rtl_path);
        if bound.is_empty() {
            return;
        }
        let t = &self.theme;
        section(ui, t, &format!("Testbench ({})", bound.len()), |ui| {
            ui.label(
                RichText::new("virtual interface of")
                    .size(12.0)
                    .color(dim(t)),
            );
            let presence = |c: &str| {
                self.tb
                    .tree
                    .as_ref()
                    .and_then(|t| t.node(c))
                    .and_then(|n| n.presence)
            };
            for (c, field) in bound {
                let short = c.strip_prefix("uvm_test_top.").unwrap_or(&c);
                // the simulator dump says this component was not created in the run
                let absent = presence(&c) == Some(Presence::StaticOnly);
                let mut text = RichText::new(format!("{short}.{field}")).size(12.0);
                if absent {
                    text = text.color(dim(t)).strikethrough();
                }
                let b = ui.add(egui::Button::new(text).small().wrap());
                let name = if absent {
                    format!("show component {c} (not created in the simulated run)")
                } else {
                    format!("show component {c}")
                };
                b.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &name));
                let hover = if absent {
                    format!("{c}\nnot created in the simulated run")
                } else {
                    c.clone()
                };
                if absent {
                    ui.label(
                        RichText::new("not created in the simulated run")
                            .size(11.0)
                            .color(dim(t)),
                    );
                }
                if b.on_hover_text(hover).clicked() {
                    out.cmds.push(Cmd::Tb(TbCmd::Reveal(c.clone())));
                }
            }
        });
    }
}

/// One row of the testbench issues: the text (wrapped), where (component or "testbench",
/// file:line) and "open" when there is a source. A click goes to the component, else the source.
fn tb_issue_row(ui: &mut Ui, t: &Theme, k: usize, i: &TreeIssue, on: bool, out: &mut Out) {
    let who = if i.component.is_empty() {
        "testbench".to_owned()
    } else {
        i.component
            .strip_prefix("uvm_test_top.")
            .unwrap_or(&i.component)
            .to_owned()
    };
    let place = i.loc.as_ref().map(|l| {
        let file = l.file.rsplit(['/', '\\']).next().unwrap_or(&l.file);
        format!("{file}:{}", l.line)
    });
    let fill = if on {
        color(t.surface_alt)
    } else {
        egui::Color32::TRANSPARENT
    };
    let r = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(
            1.0,
            color(if on { t.select } else { t.border }),
        ))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add(
                egui::Label::new(RichText::new(&i.text).size(12.5).color(color(t.text)))
                    .wrap()
                    .selectable(false),
            );
            ui.horizontal_wrapped(|ui| {
                let mut w = who.clone();
                if let Some(p) = &place {
                    w += &format!("  \u{b7}  {p}");
                }
                ui.add(
                    egui::Label::new(RichText::new(w).size(11.0).color(dim(t)))
                        .wrap()
                        .selectable(false),
                );
                if let Some(l) = &i.loc {
                    let b = ui.add(egui::Button::new(RichText::new("open").size(11.0)).small());
                    let name = format!(
                        "open testbench issue at {}:{}",
                        l.file.rsplit(['/', '\\']).next().unwrap_or(&l.file),
                        l.line
                    );
                    b.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &name));
                    if b.on_hover_text("Open in editor").clicked() {
                        out.cmds
                            .push(Cmd::OpenSource(l.file.clone(), l.line, l.col));
                    }
                }
            });
        });
    let resp = ui.interact(
        r.response.rect,
        ui.id().with(("tb_issue", k)),
        Sense::click(),
    );
    let label = format!("testbench issue: {} in {who}", i.text);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
    let resp = if i.component.is_empty() {
        resp.on_hover_text("Open the source in the editor")
    } else {
        resp.on_hover_text(format!("Show {}", i.component))
    };
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        out.cmds.push(Cmd::Tb(TbCmd::Issue(k)));
    }
}

/// Search hits in a reading order: the name equal to the query, then starting with it, then
/// containing it, each tier in natural path order (`agt_2` before `agt_10`); other hits (the
/// query matched elsewhere in the path) keep the order they came in.
fn rank_hits(hits: &mut [String], q: &str) {
    let q = q.trim().to_lowercase();
    let tier = |p: &str| {
        let name = p.rsplit('.').next().unwrap_or(p).to_lowercase();
        if q.is_empty() {
            3
        } else if name == q {
            0
        } else if name.starts_with(&q) {
            1
        } else if name.contains(&q) {
            2
        } else {
            3
        }
    };
    // a stable sort: tier 3 keeps the incoming order
    hits.sort_by(|a, b| {
        let (x, y) = (tier(a), tier(b));
        x.cmp(&y).then_with(|| {
            if x < 3 {
                natural_cmp(a, b)
            } else {
                std::cmp::Ordering::Equal
            }
        })
    });
}

/// `other` relative to the closest common ancestor with `from`.
fn relative(from: &str, other: &str) -> String {
    let a: Vec<&str> = from.split('.').collect();
    let b: Vec<&str> = other.split('.').collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    b[common.min(b.len().saturating_sub(1))..].join(".")
}

/// Where following an edit goes: the first component (tree order) of the class that was
/// edited, i.e. the class of the parent of a component that came or went, or of a component
/// whose own ports or connections changed.
fn follow_target(tree: &ComponentTree, ch: &TbChanges) -> Option<String> {
    let mut classes: BTreeSet<String> = BTreeSet::new();
    let class_of = |p: &str| tree.node(p).map(|n| n.class.clone());
    let top_level =
        |set: &[String], p: &str| !parent_of(p).is_some_and(|q| set.iter().any(|s| s == q));
    for p in ch
        .components
        .added
        .iter()
        .filter(|p| top_level(&ch.components.added, p))
        .chain(ch.components.removed.iter())
    {
        if let Some(c) = parent_of(p).and_then(class_of) {
            classes.insert(c);
        }
    }
    for p in ch.components.changed.iter() {
        if let Some(c) = parent_of(p).and_then(class_of) {
            classes.insert(c);
        }
    }
    for (a, b) in ch
        .connections
        .added
        .iter()
        .chain(ch.connections.removed.iter())
    {
        // the component that makes the connection: the common ancestor of both ends
        let x: Vec<&str> = a.split('.').collect();
        let y: Vec<&str> = b.split('.').collect();
        let n = x.iter().zip(&y).take_while(|(p, q)| p == q).count();
        if let Some(c) = class_of(&x[..n].join(".")) {
            classes.insert(c);
        }
    }
    tree.nodes
        .iter()
        .filter(|n| drawn(n.presence))
        .find(|n| classes.contains(&n.class))
        .map(|n| n.path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_times() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_190_000);
        assert_eq!(utc_time(t), "2025-12-08 10:33:20 UTC");
        assert_eq!(utc_time(SystemTime::UNIX_EPOCH), "1970-01-01 00:00:00 UTC");
    }

    #[test]
    fn search_hits_read_in_natural_order() {
        let mut h: Vec<String> = [
            "t.env.agt_10",
            "t.env.agt_2.drv",
            "t.env.agt_2",
            "t.env.x_agt",
            "t.env.agt",
            "t.env.agt_1",
        ]
        .map(str::to_owned)
        .to_vec();
        rank_hits(&mut h, "agt");
        assert_eq!(
            h,
            [
                "t.env.agt",
                "t.env.agt_1",
                "t.env.agt_2",
                "t.env.agt_10",
                "t.env.x_agt",
                "t.env.agt_2.drv"
            ]
        );
    }

    #[test]
    fn condition_texts_are_shown_as_they_are() {
        let c = NodeStatus::Conditional("only if cfg.is_active == UVM_ACTIVE".into());
        assert_eq!(
            status_text(&c).as_deref(),
            Some("only if cfg.is_active == UVM_ACTIVE")
        );
        assert_eq!(status_text(&NodeStatus::Certain), None);
        assert_eq!(presence_text(None), None);
    }

    #[test]
    fn relative_paths() {
        assert_eq!(
            relative(
                "uvm_test_top.env.master.mon",
                "uvm_test_top.env.sb.item_imp"
            ),
            "sb.item_imp"
        );
        assert_eq!(parent_of("a.b.c"), Some("a.b"));
        assert_eq!(parent_of("a"), None);
    }
}
