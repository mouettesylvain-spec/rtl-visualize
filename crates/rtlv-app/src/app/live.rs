//! Update on save (ADR-0009) as the app sees it: what to do with each build, preparing the new
//! design in the background, swapping it in within one frame with the view carried over by
//! names, and the status strip.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Frame, Margin, RichText, Ui, WidgetInfo, WidgetType};
use rtlv_db::{Design, HierPath, InstId, ModuleKey};
use rtlv_frontend::{BuildFailure, Diagnostic, FailureKind, Quality, Severity, SlangInfo};
use rtlv_heur::ConventionSet;
use rtlv_scene::ModuleScene;

use super::follow::{Chip, Follower, fresh_items};
use super::{App, Cache, Cmd, Out, TraceView, panels, path_key};
use crate::canvas::{CanvasBackend, Target};
use crate::follow::{choose, locate};
use crate::live::{Built, Cmd as Send, Event, Session, Setup, held_back};
use crate::pipeline::{Req, Resp, Retraced, Service, Source, Update, hier_label, highlight_in};
use crate::remap::{self, Seed};
use crate::state::{Action, BuildState, DiagLine, NodePath};
use crate::theme::color;
use crate::widgets::{dim, elide, strong};

/// A button of the status strip (and the View menu).
pub(super) enum LiveAction {
    Cancel,
    Rebuild,
    ShowAnyway,
    AddFile(PathBuf),
    DismissFile(PathBuf),
    ToggleProblems,
    ToggleWatch,
    /// The chip's buttons.
    ShowNew,
    DismissNew,
}

/// The versions on both sides of the latest swap (the seam for following edits).
#[derive(Clone)]
pub struct Swapped {
    pub old: Arc<Design>,
    pub new: Arc<Design>,
    pub old_focus: NodePath,
    pub focus: NodePath,
}

/// Observable state of a live session.
#[derive(Clone, Debug)]
pub struct LiveInfo {
    pub building: bool,
    pub watching: bool,
    /// Builds that ran to their end.
    pub builds: usize,
    /// Times a new version replaced the one on screen.
    pub swaps: usize,
    /// Generation on screen.
    pub generation: Option<u64>,
    /// The version on screen comes from sources with errors.
    pub partial: bool,
    /// Message of the latest build, if it failed.
    pub failure: Option<String>,
    /// What the held-back build would lose; empty: nothing is held back.
    pub held: Vec<String>,
    /// A new version is prepared but not shown yet.
    pub pending: bool,
    /// New source files that are not part of the build.
    pub unlisted: Vec<PathBuf>,
    pub diagnostics: Vec<Diagnostic>,
    pub slang: Option<SlangInfo>,
}

/// Everything of the current view that has to be computed on a new design before it can be
/// shown. When it differs at the time of the swap, the preparation starts over.
#[derive(PartialEq)]
struct Needs {
    /// Member of the traced item whose code is shown.
    member: Option<String>,
    markers: bool,
    /// The design-wide issue list is on screen.
    design_issues: bool,
    root: usize,
    focus: NodePath,
    /// The paths of the old view mean the same module tree as those of the new one.
    kept: bool,
    /// The top on screen is gone, but its module is instantiated elsewhere.
    relocated: bool,
    /// The focus follows an edit.
    moved: bool,
    /// An edited module the view may not go to by itself.
    offer: Option<(usize, NodePath)>,
    /// The camera may be moved.
    may_move: bool,
    /// Module of the info panel.
    want: NodePath,
    /// Tree nodes whose children are loaded.
    tree: BTreeSet<NodePath>,
    raw: bool,
    globals: bool,
    bundles: BTreeSet<(String, String)>,
    trace: Option<(NodePath, Seed)>,
    /// Counts changes of conventions, options, expansion and arrangement.
    epoch: u64,
}

struct Staged {
    built: Box<Built>,
    needs: Needs,
    service: Service,
    got: Vec<Resp>,
}

pub(super) struct Live {
    session: Session,
    top: String,
    watching: bool,
    /// Start of the running build.
    started: Option<Instant>,
    cancelled: bool,
    took: Duration,
    diagnostics: Vec<Diagnostic>,
    slang: Option<SlangInfo>,
    failure: Option<String>,
    partial: bool,
    held: Option<(Box<Built>, Vec<String>)>,
    staged: Option<Box<Staged>>,
    /// A prepared version waits for a drag or dialog to end.
    deferred: bool,
    shown: Option<u64>,
    unlisted: Vec<PathBuf>,
    dismissed: BTreeSet<PathBuf>,
    problems_open: bool,
    builds: usize,
    swaps: usize,
    last_swap: Option<Swapped>,
    /// What the latest swap had to say.
    note: Option<String>,
    pub follow: Follower,
}

fn diag_line(d: &Diagnostic) -> DiagLine {
    DiagLine {
        severity: match d.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        }
        .to_owned(),
        text: d.to_string(),
    }
}

fn failure_text(f: &BuildFailure) -> String {
    match f.kind {
        FailureKind::SlangUnavailable => format!(
            "slang was not found. Install slang or set RTLV_SLANG to its path. ({})",
            f.message
        ),
        _ => f.message.clone(),
    }
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Keep the start and (mostly) the end of a long message.
fn elide_middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_owned();
    }
    let head: String = s.chars().take(max / 4).collect();
    let tail: String = s.chars().skip(n - (max - max / 4 - 1)).collect();
    format!("{head}\u{2026}{tail}")
}

fn root_key(design: &Design, root: usize) -> Option<ModuleKey> {
    design.roots().get(root).map(|r| r.1)
}

impl App {
    /// Use this slang binary for live sessions started from now on.
    pub fn set_slang(&mut self, path: Option<PathBuf>) {
        self.slang_path = path;
    }

    /// Turn "update on save" on or off (before or during a session).
    pub fn set_watch(&mut self, on: bool) {
        self.watch_off = !on;
        if let Some(l) = &mut self.live
            && l.watching != on
        {
            l.watching = on;
            l.session.send(Send::SetWatching(on));
        }
    }

    pub fn live_info(&self) -> Option<LiveInfo> {
        let l = self.live.as_ref()?;
        Some(LiveInfo {
            building: l.started.is_some(),
            watching: l.watching,
            builds: l.builds,
            swaps: l.swaps,
            generation: l.shown,
            partial: l.partial,
            failure: l.failure.clone(),
            held: l.held.as_ref().map_or_else(Vec::new, |h| h.1.clone()),
            pending: l.staged.is_some(),
            unlisted: l.unlisted.clone(),
            diagnostics: l.diagnostics.clone(),
            slang: l.slang.clone(),
        })
    }

    pub fn last_swap(&self) -> Option<&Swapped> {
        self.live.as_ref()?.last_swap.as_ref()
    }

    /// Abandon the running build.
    pub fn cancel_build(&mut self) {
        if let Some(l) = &self.live {
            l.session.send(Send::Cancel);
        }
    }

    pub fn rebuild(&mut self) {
        if let Some(l) = &self.live {
            l.session.send(Send::Rebuild);
        }
    }

    /// Unfold or fold the list of problems.
    pub fn toggle_problems(&mut self) {
        self.live_action(LiveAction::ToggleProblems);
    }

    /// Compile a new file too, until the app is closed.
    pub fn add_file_for_session(&mut self, file: PathBuf) {
        if let Some(l) = &mut self.live {
            l.unlisted.retain(|f| *f != file);
            l.session.send(Send::AddFile(file));
        }
    }

    /// Show the partial build that was held back.
    pub fn show_anyway(&mut self) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        if let Some((built, _)) = live.held.take() {
            if self.service.is_some() {
                live.staged = Some(self.stage(&live, built));
            } else {
                self.first_design(&mut live, built);
            }
        }
        self.live = Some(live);
    }

    pub(super) fn live_action(&mut self, a: LiveAction) {
        match a {
            LiveAction::Cancel => self.cancel_build(),
            LiveAction::Rebuild => self.rebuild(),
            LiveAction::ShowAnyway => self.show_anyway(),
            LiveAction::AddFile(f) => self.add_file_for_session(f),
            LiveAction::DismissFile(f) => {
                if let Some(l) = &mut self.live {
                    l.unlisted.retain(|x| *x != f);
                    l.dismissed.insert(f);
                }
            }
            LiveAction::ToggleProblems => {
                if let Some(l) = &mut self.live {
                    l.problems_open = !l.problems_open;
                }
            }
            LiveAction::ToggleWatch => self.set_watch(self.watch_off),
            LiveAction::ShowNew => self.show_new(),
            LiveAction::DismissNew => self.dismiss_new(),
        }
    }

    /// Begin a live session for a source build.
    pub(super) fn start_live(&mut self, ctx: &egui::Context, source: &Source) {
        let Source::Sv {
            files,
            filelists,
            incdirs,
            defines,
            top,
            cache,
        } = source
        else {
            return;
        };
        let conventions = if self.use_convention_files {
            [
                &self.editor.user_path,
                &self.editor.workspace_path,
                &self.editor.workspace_fallback,
            ]
            .into_iter()
            .filter_map(Clone::clone)
            .collect()
        } else {
            Vec::new()
        };
        let setup = Setup {
            config: rtlv_frontend::SlangConfig {
                files: files.clone(),
                filelists: filelists.clone(),
                incdirs: incdirs.clone(),
                defines: defines.clone(),
                top: Some(top.clone()),
                uvm: self.tb.uvm.clone(),
                ..Default::default()
            },
            cache: cache.clone(),
            watch: !self.watch_off,
            conventions,
            slang: self.slang_path.clone(),
        };
        self.state.build = BuildState::Running(format!("running slang (top {top})"));
        let follow = self.listen(ctx);
        self.live = Some(Box::new(Live {
            follow,
            session: Session::start(setup, Some(ctx.clone())),
            top: top.clone(),
            watching: !self.watch_off,
            started: Some(Instant::now()),
            cancelled: false,
            took: Duration::ZERO,
            diagnostics: Vec::new(),
            slang: None,
            failure: None,
            partial: false,
            held: None,
            staged: None,
            deferred: false,
            shown: None,
            unlisted: Vec::new(),
            dismissed: BTreeSet::new(),
            problems_open: false,
            builds: 0,
            swaps: 0,
            last_swap: None,
            note: None,
        }));
    }

    pub(super) fn pump_live(&mut self) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        self.poll_notices(&mut live);
        for e in live.session.poll() {
            self.live_event(&mut live, e);
        }
        self.advance_swap(&mut live);
        self.follow_requests(&mut live);
        self.live = Some(live);
    }

    fn live_event(&mut self, live: &mut Live, event: Event) {
        match event {
            Event::Notice(n) => self.notice = Some(n),
            Event::Started => {
                live.started = Some(Instant::now());
                live.cancelled = false;
                // before the first design; a failure card stays up while the fix is built
                if self.service.is_none() && !matches!(self.state.build, BuildState::Failed { .. })
                {
                    let m = format!("running slang (top {})", live.top);
                    self.dispatch(Action::BuildProgress(m));
                }
            }
            Event::Cancelled => {
                live.started = None;
                live.cancelled = true;
                if self.service.is_none() {
                    self.dispatch(Action::BuildFailed {
                        message: "build cancelled".to_owned(),
                        diags: Vec::new(),
                    });
                }
            }
            Event::Conventions => self.reload_conventions(),
            Event::Watching(w) => {
                let project = self.project_dir().map(std::path::Path::to_path_buf);
                live.follow.watching(&w, project);
            }
            Event::Finished {
                result,
                took,
                unlisted,
                saved,
            } => {
                live.follow.saved.extend(saved);
                live.started = None;
                live.cancelled = false;
                live.builds += 1;
                live.took = took;
                live.unlisted = unlisted
                    .into_iter()
                    .filter(|f| !live.dismissed.contains(f))
                    .collect();
                // a newer result replaces what was held back
                live.held = None;
                let finished = result.is_ok();
                match result {
                    Ok(built) => self.built(live, built),
                    Err(f) => {
                        let message = failure_text(&f);
                        live.diagnostics = f.diagnostics.clone();
                        live.slang = f.slang.clone().or(live.slang.take());
                        live.failure = Some(message.clone());
                        if self.service.is_none() {
                            self.dispatch(Action::BuildFailed {
                                message,
                                diags: f.diagnostics.iter().map(diag_line).collect(),
                            });
                        }
                    }
                }
                // what stays on screen may point at lines that have moved
                if !finished || live.staged.is_none() {
                    self.refresh_code();
                }
                // a build leaves much freed memory behind, whether or not it is shown
                crate::memory::release(());
            }
        }
    }

    /// A build produced a design: the ADR-0009 acceptance policy, against what is on screen.
    fn built(&mut self, live: &mut Live, built: Box<Built>) {
        live.follow.saved.extend(built.added.iter().cloned());
        live.diagnostics = built.build.diagnostics.clone();
        live.slang = Some(built.build.slang.clone());
        live.failure = None;
        let Some(shown) = self.design().cloned() else {
            self.first_design(live, built);
            return;
        };
        if live.shown == Some(built.build.generation) {
            // the sources are back to what is on screen
            live.staged = None;
            live.follow.shown(&built);
            self.set_source_hashes(built.stamps.clone());
            live.partial = built.build.quality == Quality::Partial;
            return;
        }
        let why = held_back(&shown, &built);
        if why.is_empty() {
            live.staged = Some(self.stage(live, built));
        } else {
            live.held = Some((built, why));
        }
    }

    fn first_design(&mut self, live: &mut Live, built: Box<Built>) {
        let Some(ctx) = self.ctx.clone() else {
            return;
        };
        self.build_summary = Some(summary(&built, live.took));
        live.shown = Some(built.build.generation);
        live.partial = built.build.quality == Quality::Partial;
        live.session.send(Send::Displayed(built.build.generation));
        live.follow.shown(&built);
        self.sources.hashes = built.stamps.clone();
        self.attach_design(&ctx, built.design);
    }

    /// What the view needs from the new version: what is shown now carried over by names, or
    /// the module an edit is about (ADR-0009).
    fn needs(&self, live: &Live, built: &Built) -> Option<Needs> {
        let new = &*built.design;
        let old = self.design()?;
        let s = &self.state.session;
        let old_root = root_key(old, s.root)?;
        let name = &old.roots()[s.root].0;
        let extras = &built.tops.extras;
        let found = new.roots().iter().position(|r| r.0 == *name);
        let (root, mut focus, relocated) = match found {
            Some(i) => {
                let to = (new, root_key(new, i)?);
                (
                    i,
                    remap::map_path((&**old, old_root), to, &s.focus).0,
                    false,
                )
            }
            None => {
                let was = remap::module_at(old, old_root, &s.focus);
                match was.and_then(|m| locate(new, 0, &[], m.def_name(), extras)) {
                    Some((r, p)) => (r, p, true),
                    None => (0, NodePath::new(), false),
                }
            }
        };
        let new_root = root_key(new, root)?;
        // a module at the path, not merely an instance
        while !focus.is_empty() && remap::module_at(new, new_root, &focus).is_none() {
            focus.pop();
        }
        let here = remap::module_at(new, new_root, &focus);
        let f = &live.follow;
        let target = choose(
            &built.sources,
            &f.texts,
            &f.saved,
            f.hint(),
            here.as_ref().map(|m| m.def_name()),
        )
        .and_then(|def| locate(new, root, &focus, &def, extras))
        .filter(|t| (t.0, &t.1) != (root, &focus));
        let may_move = self.may_move();
        let (to_root, focus, offer, moved) = match target {
            Some((r, p)) if may_move => (r, p, None, true),
            other => (root, focus, other, false),
        };
        let kept = found.is_some() && to_root == root;
        let to_key = root_key(new, to_root)?;
        let (from, to) = ((&**old, old_root), (new, to_key));
        let module = |p: &NodePath| remap::module_at(new, to_key, p).is_some();
        let map = |p: &NodePath| kept.then(|| remap::map_whole(from, to, p)).flatten();
        let want = s
            .selection
            .as_ref()
            .and_then(map)
            .filter(|p| p.starts_with(&focus) && *p != focus)
            .unwrap_or_else(|| focus.clone());
        let mut tree: BTreeSet<NodePath> = (0..=focus.len()).map(|k| focus[..k].to_vec()).collect();
        if kept {
            tree.extend(
                self.cache
                    .children
                    .keys()
                    .chain(&s.expanded)
                    .filter_map(map)
                    .filter(|p| module(p)),
            );
        }
        let trace = self.trace.as_ref().filter(|_| kept).and_then(|t| {
            let seed = remap::describe(old, &t.origin, t.id, t.net)?;
            let path = map(&t.path).filter(|p| module(p))?;
            Some((path, seed))
        });
        Some(Needs {
            root: to_root,
            focus,
            kept,
            relocated,
            moved,
            offer,
            may_move,
            want,
            tree,
            raw: s.raw,
            globals: s.show_globals,
            bundles: remap::map_bundles(old, new, &s.bundle_expanded),
            trace,
            member: self.trace.as_ref().and_then(|t| t.member_name()),
            markers: s.markers,
            design_issues: self.issues.open,
            epoch: self.view_epoch,
        })
    }

    /// Start computing the current view on the new design, on its own worker.
    fn stage(&mut self, live: &Live, built: Box<Built>) -> Box<Staged> {
        let needs = self.needs(live, &built).unwrap_or_else(|| Needs {
            root: 0,
            focus: Vec::new(),
            kept: false,
            relocated: false,
            moved: false,
            offer: None,
            may_move: false,
            want: Vec::new(),
            tree: BTreeSet::from([Vec::new()]),
            raw: self.state.session.raw,
            globals: self.state.session.show_globals,
            bundles: self.state.session.bundle_expanded.clone(),
            trace: None,
            member: None,
            markers: self.state.session.markers,
            design_issues: self.issues.open,
            epoch: self.view_epoch,
        });
        let conv: ConventionSet = self
            .conventions
            .clone()
            .unwrap_or_else(|| self.editor.effective());
        let mut service = Service::spawn(built.design.clone(), needs.root, conv, self.ctx.clone());
        service.send(Req::Options {
            raw: needs.raw,
            show_globals: needs.globals,
        });
        service.send(Req::Markers(needs.markers));
        service.send(Req::Sources(self.source_context(Some(&built.stamps))));
        // the new version is drawn like the old one wherever it can be
        if let Some(s) = &self.service {
            service.set_hints(s.hints());
        }
        service.send(Req::Expanded(
            needs
                .bundles
                .iter()
                .filter_map(|(m, b)| {
                    Some(rtlv_scene::ExpandKey {
                        module: ModuleKey::from_hex(m)?,
                        bundle: b.clone(),
                    })
                })
                .collect(),
        ));
        service.send(Req::Arrangement(self.arrangement().clone()));
        service.send(Req::Groups(self.state.session.groups_expanded.clone()));
        for p in &needs.tree {
            service.send(Req::Children(p.clone()));
        }
        service.send(Req::Scene(needs.focus.clone()));
        service.send(Req::Info(needs.want.clone()));
        service.send(Req::Bundles(needs.want.clone()));
        if !needs.raw {
            service.send(Req::Suggest(needs.want.clone()));
        }
        if let Some((p, seed)) = &needs.trace {
            service.send(Req::Retrace(p.clone(), seed.clone(), needs.member.clone()));
        }
        if needs.markers {
            service.send(Req::Issues(needs.focus.clone()));
            if needs.design_issues {
                service.send(Req::DesignIssues);
            }
        }
        // what changed, in the view to be shown and in the module offered
        if let Some(old) = self.design() {
            let here = (needs.root, needs.focus.clone());
            for (root, path) in std::iter::once(here).chain(needs.offer.clone()) {
                service.send(Req::Changes {
                    root,
                    path,
                    old: old.clone(),
                });
            }
        }
        Box::new(Staged {
            built,
            needs,
            service,
            got: Vec::new(),
        })
    }

    /// Swap the prepared version in as soon as it is complete and nothing forbids it.
    fn advance_swap(&mut self, live: &mut Live) {
        live.deferred = false;
        let Some(staged) = live.staged.as_mut() else {
            return;
        };
        staged.got.extend(staged.service.poll());
        // answers still due from the old worker (a search, a trace) belong to the view that
        // is carried over
        if !staged.service.is_idle() || self.service.as_ref().is_some_and(|s| !s.is_idle()) {
            if let Some(c) = &self.ctx {
                c.request_repaint_after(Duration::from_millis(10));
            }
            return;
        }
        if self.canvas.is_dragging() || self.dialog.is_some() || self.confirm_delete.is_some() {
            live.deferred = true;
            if let Some(c) = &self.ctx {
                c.request_repaint_after(Duration::from_millis(50));
            }
            return;
        }
        let Some(staged) = live.staged.take() else {
            return;
        };
        if self
            .needs(live, &staged.built)
            .is_some_and(|n| n != staged.needs)
        {
            // the user moved on meanwhile
            live.staged = Some(self.stage(live, staged.built));
            return;
        }
        self.swap(live, *staged);
    }

    /// Replace everything of the old design in one go.
    fn swap(&mut self, live: &mut Live, staged: Staged) {
        let Staged {
            built,
            needs,
            service,
            got,
        } = staged;
        let new = built.design.clone();
        let Some(old) = self.design().cloned() else {
            return;
        };
        let (Some(old_root), Some(new_root)) = (
            root_key(&old, self.state.session.root),
            root_key(&new, needs.root),
        ) else {
            return;
        };
        let (from, to) = ((&*old, old_root), (&*new, new_root));
        let mut cache = Cache::default();
        let mut retraced: Option<Box<Retraced>> = None;
        let mut failed = None;
        let (mut here, mut there): (Option<Box<Update>>, Option<Box<Update>>) = (None, None);
        for r in got {
            match r {
                Resp::Children(p, res) => {
                    cache.requested_children.insert(p.clone());
                    cache.children.insert(p, res);
                }
                Resp::Scene(p, Ok(sc)) => cache.scene = Some((p, sc)),
                Resp::Scene(_, Err(e)) => failed = Some(e),
                Resp::Info(p, i, f) => {
                    cache.requested_info.insert(p.clone());
                    cache.flags.insert(p.clone(), f);
                    cache.info.insert(p, i);
                }
                Resp::Bundles(p, d) => {
                    cache.requested_bundles.insert(p.clone());
                    cache.bundles.insert(p, d);
                }
                Resp::Suggest(p, d) => {
                    cache.requested_suggestions.insert(p.clone());
                    cache.suggestions.insert(p, d);
                }
                Resp::Retraced(r) => retraced = r,
                Resp::Issues(p, r) => {
                    cache.requested_issues.insert(p.clone());
                    cache.issues.insert(p, r);
                }
                Resp::DesignIssues(r) => {
                    cache.requested_design_issues = true;
                    cache.design_issues = Some(r);
                }
                Resp::Changes(root, path, u) => {
                    if root == needs.root && path == needs.focus {
                        here = u;
                    } else {
                        there = u;
                    }
                }
                _ => {}
            }
        }
        let Some((focus, scene)) = cache.scene.clone() else {
            let why = failed.unwrap_or_else(|| "no view".to_owned());
            live.failure = Some(format!("cannot show the new version: {why}"));
            return;
        };

        let mut notes: Vec<String> = Vec::new();
        let old_focus = self.state.session.focus.clone();
        let old_name = &old.roots()[self.state.session.root].0;
        let same_root = needs.kept;
        let label = hier_label(
            &new,
            &HierPath {
                root: new_root,
                insts: focus.iter().map(|i| InstId(*i)).collect(),
            },
        );
        if !new.roots().iter().any(|r| r.0 == *old_name) {
            notes.push(if needs.relocated {
                format!("{old_name} is instantiated now: showing {label}")
            } else {
                format!("top {old_name} is gone")
            });
        }
        let map = |p: &NodePath| same_root.then(|| remap::map_whole(from, to, p)).flatten();
        if same_root && !needs.moved {
            let (_, lost) = remap::map_path(from, to, &old_focus);
            if let Some(name) = lost {
                notes.push(format!("{name} is gone: showing {label}"));
            } else if focus.len() < old_focus.len() {
                notes.push(format!("the module is unresolved now: showing {label}"));
            }
        }
        // the selection, or nothing if it is gone
        let selection = self.state.session.selection.clone();
        let selection = selection.and_then(|s| {
            let p = map(&s).filter(|p| p.starts_with(&focus) && *p != focus);
            if p.is_none() && !needs.moved && notes.is_empty() && map(&s).is_none() {
                notes.push("the selected instance is gone".to_owned());
            }
            p
        });

        // search results and the highlighted entry
        let search = &mut self.state.search;
        let current = search.sel;
        let mut sel = 0;
        let mut hits = Vec::new();
        for (i, h) in search.results.iter().enumerate() {
            if let Some(h) = same_root.then(|| remap::map_hit(from, to, h)).flatten() {
                if i == current {
                    sel = hits.len();
                }
                hits.push(h);
            }
        }
        search.results = hits;
        search.sel = sel;

        self.pending_fly = self
            .pending_fly
            .take()
            .filter(|_| !needs.moved)
            .as_ref()
            .and_then(map);
        self.pending_net = self.pending_net.take().and_then(|(p, n)| {
            let q = map(&p)?;
            let o = remap::module_at(&old, old_root, &p)?;
            let name = o.string(o.nets.get(n as usize)?.name);
            let id = remap::net_named(&*remap::module_at(&new, new_root, &q)?, name)?;
            Some((q, id.0))
        });
        let texts: BTreeMap<String, NodePath> = std::iter::once(&old_focus)
            .chain(self.cache.info.keys())
            .map(|p| (path_key(p), p.clone()))
            .collect();
        self.expanded_text = std::mem::take(&mut self.expanded_text)
            .into_iter()
            .filter_map(|k| {
                let (path, what) = k.split_once(':')?;
                let p = map(texts.get(path)?)?;
                Some(format!("{}:{what}", path_key(&p)))
            })
            .collect();
        self.previews.pinned = self
            .previews
            .pinned
            .take()
            .and_then(|(p, f)| Some((map(&p)?, f)));
        self.previews.hovered = None;
        self.remap_selection(from, to, same_root);
        if needs.moved {
            self.clear_signal_selection();
            self.previews = Default::default();
        }

        let s = &mut self.state.session;
        s.expanded = s.expanded.iter().filter_map(map).collect();
        if needs.moved {
            s.expanded
                .extend((0..focus.len()).map(|k| focus[..k].to_vec()));
        }
        s.bundle_expanded = needs.bundles.clone();
        s.root = needs.root;
        s.focus = focus.clone();
        s.selection = selection;
        self.root_names = new.roots().iter().map(|r| r.0.clone()).collect();

        // the old worker may still be busy: let it end elsewhere
        let before = self.service.replace(service);
        crate::memory::release(before);
        self.cache = cache;
        self.preview_req = None;
        self.marked = None;
        // an issue of the old version means nothing in the new one
        self.issues.forget();
        self.pending_jump = None;
        self.sources.hashes = built.stamps.clone();

        let trace = self.trace.take();
        let had_trace = trace.is_some();
        self.trace = trace.zip(retraced).map(|(t, r)| {
            let selected = t.selected.and_then(|i| {
                let was = t.result.as_ref()?.rows.get(i)?;
                r.result
                    .rows
                    .iter()
                    .position(|x| x.role == was.role && x.label == was.label)
            });
            TraceView {
                path: r.path,
                id: r.id,
                selected,
                expand: super::panel_expand(&r.origin, r.id),
                origin: r.origin,
                downstream: t.downstream,
                net: r.net,
                member: r.result.member,
                jump: None,
                result: Some(r.result),
            }
        });
        if had_trace && self.trace.is_none() {
            notes.push("the traced signal is gone: trace closed".to_owned());
        }
        let lit = self.lit_in(&new, &focus, &scene);

        // what is new in this view is marked, and framed if the camera may move; a module
        // that is new as a whole simply opens
        let (items, around) = here
            .as_ref()
            .filter(|u| !u.changes.whole_new)
            .map_or_else(Default::default, |u| {
                (fresh_items(&u.marks), u.marks.bounds)
            });
        let frame = (needs.may_move && !items.is_empty()).then(|| Target {
            items: items.clone(),
            around,
        });
        self.canvas
            .update_scene(scene.clone().into(), frame.as_ref());
        let enterable = self.enterable(&scene);
        self.canvas.set_enterable(enterable);
        self.canvas.set_highlight(lit);
        self.mark_fresh(&items);
        live.follow.chip = match (needs.offer.clone(), there) {
            (Some((root, path)), Some(u)) => Some(Chip {
                root,
                path,
                update: u.into(),
            }),
            _ => here
                .filter(|u| !u.changes.whole_new && u.changes.new_items() > 0)
                .map(|u| Chip {
                    root: needs.root,
                    path: focus.clone(),
                    update: u.into(),
                }),
        };
        self.sync_canvas_selection();
        self.try_fly();
        self.try_net();

        let generation = built.build.generation;
        self.build_summary = Some(summary(&built, live.took));
        self.state.build = BuildState::Ready("updated".to_owned());
        live.shown = Some(generation);
        live.partial = built.build.quality == Quality::Partial;
        live.follow.shown(&built);
        live.swaps += 1;
        live.session.send(Send::Displayed(generation));
        live.last_swap = Some(Swapped {
            old,
            new,
            old_focus,
            focus,
        });
        // what was said about the previous swap no longer holds
        if live.note.is_some() && self.notice == live.note {
            self.notice = None;
        }
        live.note = (!notes.is_empty()).then(|| notes.join("; "));
        if live.note.is_some() {
            self.notice = live.note.clone();
        }
        // the testbench of the new version: re-resolved, what is new marked
        self.tb_load(&built.design, Some(needs.may_move));
        if let Some(p) = &self.session_path {
            let _ = self.state.session.save(p);
        }
        // a held-back build is judged against what is shown now
        if let Some((held, _)) = live.held.take() {
            self.built(live, held);
        }
    }

    fn lit_in(
        &self,
        design: &Design,
        focus: &NodePath,
        scene: &Arc<ModuleScene>,
    ) -> HashSet<rtlv_render::Id> {
        let Some(t) = &self.trace else {
            return HashSet::new();
        };
        match (&t.result, t.shown_nets()) {
            (Some(r), _) if t.path == *focus && !t.downstream => r.lit.clone(),
            (_, Some(nets)) => highlight_in(design, scene, &nets),
            _ => HashSet::new(),
        }
    }

    /// A convention file was saved (by the editor, or by us).
    fn reload_conventions(&mut self) {
        if self.use_convention_files {
            self.poll_conventions();
        }
    }

    // ------------------------------------------------------------ drawing

    /// The status strip, and the problem list above it when unfolded.
    pub(super) fn live_panels(&self, ctx: &egui::Context, out: &mut Out) {
        let Some(live) = &self.live else {
            return;
        };
        let t = &self.theme;
        egui::TopBottomPanel::bottom("live")
            .frame(panels::bar_frame(t, 4))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| self.live_strip(ui, live, out));
            });
        if live.problems_open {
            egui::TopBottomPanel::bottom("problems")
                .frame(
                    Frame::new()
                        .fill(color(t.surface))
                        .inner_margin(Margin::same(10)),
                )
                .resizable(true)
                .default_height(170.0)
                .height_range(80.0..=420.0)
                .show(ctx, |ui| self.problem_list(ui, live, out));
        }
        if live.started.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn live_strip(&self, ui: &mut Ui, live: &Live, out: &mut Out) {
        let t = &self.theme;
        let error = ui.visuals().error_fg_color;
        let warn = ui.visuals().warn_fg_color;
        let text = |s: String, c| RichText::new(s).size(11.5).color(c);
        let button = |ui: &mut Ui, label: &str| {
            let r = ui.add(egui::Button::new(RichText::new(label).size(11.5)).small());
            r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
            r.clicked()
        };
        let mut act = |a: LiveAction| out.cmds.push(Cmd::Live(a));
        let has_design = self.service.is_some();
        if let Some(since) = live.started {
            let s = since.elapsed().as_secs_f32();
            ui.label(text(format!("building… {s:.1} s"), color(t.text)));
            if button(ui, "Cancel build") {
                act(LiveAction::Cancel);
            }
        }
        if live.deferred {
            ui.label(text(
                "update ready: waiting for the drag or dialog to end".into(),
                color(t.text),
            ));
        } else if let Some((_, why)) = &live.held {
            let all = why.join("\n");
            let first = why.first().map_or("", String::as_str);
            let more = match why.len() {
                0 | 1 => String::new(),
                n => format!(" (+{} more)", n - 1),
            };
            ui.label(text(
                format!("update held back: {}{more}", elide(first, 60)),
                warn,
            ))
            .on_hover_text(all);
            if button(ui, "Show anyway") {
                act(LiveAction::ShowAnyway);
            }
        } else if let Some(f) = &live.failure {
            let tail = if has_design {
                "showing the last good version"
            } else if live.watching {
                "waiting for a fix"
            } else {
                "not watching"
            };
            ui.label(text(format!("build failed: {tail}"), error))
                .on_hover_text(f);
        } else if live.cancelled {
            ui.label(text("build cancelled".into(), warn));
            if button(ui, "Rebuild") {
                act(LiveAction::Rebuild);
            }
        } else if live.started.is_none() {
            if live.partial {
                ui.label(text("partial: the sources have errors".into(), error));
            } else {
                let ms = live.took.as_secs_f64() * 1e3;
                ui.label(text(format!("up to date ({ms:.0} ms)"), dim(t)));
            }
        }
        if !live.watching {
            ui.separator();
            ui.label(text("update on save is off".into(), dim(t)));
        }
        let count = |s: Severity| live.diagnostics.iter().filter(|d| d.severity == s).count();
        let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
        if errors + warnings > 0 || live.held.is_some() {
            ui.separator();
            let label = format!(
                "{}, {}",
                plural(errors, "error"),
                plural(warnings, "warning")
            );
            let c = if errors > 0 { error } else { warn };
            let name = format!("Problems: {errors} errors, {warnings} warnings");
            let b = egui::Button::new(text(label, c))
                .small()
                .selected(live.problems_open);
            let r = ui.add(b).on_hover_text("Show or hide the list of problems");
            r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &name));
            if r.clicked() {
                act(LiveAction::ToggleProblems);
            }
        }
        for f in live.unlisted.iter().filter(|f| f.is_file()) {
            ui.separator();
            let name = f.file_name().map_or_else(
                || f.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            ui.label(text(
                format!("{} is not in the filelist", elide(&name, 40)),
                warn,
            ))
            .on_hover_text(f.display().to_string());
            if button(ui, "Add for this session") {
                act(LiveAction::AddFile(f.clone()));
            }
            if button(ui, "Ignore") {
                act(LiveAction::DismissFile(f.clone()));
            }
        }
        if let Some(s) = &live.slang {
            ui.separator();
            ui.label(text(elide(&s.version, 40), dim(t)))
                .on_hover_text(s.path.display().to_string());
            if let Some(n) = &s.notice {
                // the reason is at the end, after the binary's path
                ui.label(text(elide_middle(n, 110), warn)).on_hover_text(n);
            }
        }
    }

    fn problem_list(&self, ui: &mut Ui, live: &Live, out: &mut Out) {
        let t = &self.theme;
        ui.horizontal(|ui| {
            let title = strong(ui, "Problems", 13.0);
            ui.label(title);
            if ui.small_button("Hide").clicked() {
                out.cmds.push(Cmd::Live(LiveAction::ToggleProblems));
            }
        });
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let line = |s: String, c| RichText::new(s).monospace().size(12.0).color(c);
                if let Some(f) = &live.failure {
                    let c = ui.visuals().error_fg_color;
                    ui.add(egui::Label::new(line(f.clone(), c)).wrap());
                }
                if let Some((_, why)) = &live.held {
                    for w in why {
                        let c = ui.visuals().warn_fg_color;
                        ui.add(egui::Label::new(line(format!("held back: {w}"), c)).wrap());
                    }
                }
                let mut sorted: Vec<&Diagnostic> = live.diagnostics.iter().collect();
                sorted.sort_by_key(|d| match d.severity {
                    Severity::Error => 0,
                    Severity::Warning => 1,
                    Severity::Note => 2,
                });
                for d in sorted.into_iter().take(500) {
                    let c = match d.severity {
                        Severity::Error => ui.visuals().error_fg_color,
                        Severity::Warning => ui.visuals().warn_fg_color,
                        Severity::Note => dim(t),
                    };
                    let label = egui::Label::new(line(d.to_string(), c)).wrap();
                    match &d.file {
                        Some(file) => {
                            let r = ui
                                .add(label.sense(egui::Sense::click()))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Open in editor");
                            if r.clicked() {
                                out.cmds.push(Cmd::OpenSource(file.clone(), d.line, d.col));
                            }
                        }
                        None => {
                            ui.add(label);
                        }
                    }
                }
            });
    }

    /// What the failure card adds while a live session watches.
    pub(super) fn live_waiting(&self) -> Option<&'static str> {
        let l = self.live.as_ref()?;
        Some(if l.watching {
            "Watching the sources: the view appears when a save builds."
        } else {
            "Update on save is off."
        })
    }

    pub(super) fn live_pending(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.staged.is_some())
    }
}

fn summary(built: &Built, took: Duration) -> String {
    let b = &built.build;
    let changed = b.modules.iter().filter(|m| m.changed).count();
    format!(
        "{}, {changed} changed, in {:.0} ms",
        plural(b.modules.len(), "module"),
        took.as_secs_f64() * 1e3
    )
}
