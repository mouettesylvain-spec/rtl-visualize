//! Following edits (ADR-0009) as far as the view is concerned: what the user is doing (and so
//! whether the view may move), the "+N items" chip, the other tops, and what editors tell us
//! over the notification socket.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::{Align2, Rect, RichText, Ui, WidgetInfo, WidgetType, vec2};
use rtlv_cli::ipc::{Listener, Notice, canonical, check_nvim_server};
use rtlv_frontend::WatchSet;
use rtlv_render::Id;
use rtlv_scene::SceneChanges;

use super::{App, Cmd, Out, live::Live, live::LiveAction};
use crate::canvas::{CanvasBackend, CanvasCmd, Target};
use crate::follow::{Hint, ModSource, Texts, definition_at, first_in, locate, texts};
use crate::live::{Built, Tops};
use crate::pipeline::{Service, Update};
use crate::state::{Action, NodePath};
use crate::widgets::{floating, primary_button, strong};

/// The camera is not moved by an update this long after the user's last input.
pub const QUIET: Duration = Duration::from_secs(5);
/// A saved-file hint older than this says nothing about the next version.
const HINT_LIFE: Duration = Duration::from_secs(120);
/// "Show this module" waits this long for a version that has it.
const SHOW_LIFE: Duration = Duration::from_secs(60);

/// The offer to look at what an update brought.
pub(super) struct Chip {
    pub root: usize,
    pub path: NodePath,
    pub update: Arc<Update>,
}

/// An explicit "show this module" not fulfilled yet.
struct Wanted {
    hint: Hint,
    at: Instant,
    told: bool,
}

/// What a live session remembers for following.
#[derive(Default)]
pub(super) struct Follower {
    /// Files saved since the version on screen.
    pub saved: BTreeSet<PathBuf>,
    hint: Option<(Hint, Instant)>,
    wanted: Option<Wanted>,
    /// Modules of the version on screen.
    sources: Vec<ModSource>,
    pub texts: Texts,
    /// Tops of the latest build.
    pub tops: Tops,
    pub chip: Option<Chip>,
    /// "Show" was pressed: mark and frame once that module is on screen.
    show_chip: bool,
    listener: Option<Listener>,
    notices: Option<Receiver<Notice>>,
}

impl Follower {
    pub fn hint(&self) -> Option<&Hint> {
        let h = self.hint.as_ref().filter(|h| h.1.elapsed() < HINT_LIFE);
        h.map(|h| &h.0)
    }

    /// `built` is what is on screen now.
    pub fn shown(&mut self, built: &Built) {
        if self.hint().is_some_and(|h| self.saved.contains(&h.file)) {
            self.hint = None;
        }
        self.saved.clear();
        self.texts = texts(&built.sources);
        self.sources = built.sources.clone();
        self.tops = built.tops.clone();
    }

    pub fn watching(&mut self, watch: &WatchSet, project: Option<PathBuf>) {
        let Some(l) = &mut self.listener else {
            return;
        };
        let mut dirs = watch.dirs.clone();
        dirs.extend(project);
        if let Err(e) = l.set_watched(&watch.files, &dirs) {
            eprintln!("rtlv: cannot record the watched files: {e}");
        }
    }
}

/// What is shown of the chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipInfo {
    pub text: String,
    /// Dotted path of the module it is about.
    pub module: String,
    pub new_items: usize,
}

/// The items an update's framing and marker are about.
pub(super) fn fresh_items(marks: &SceneChanges) -> Vec<Id> {
    if !marks.added.is_empty() {
        marks.added.clone()
    } else if marks.new_items > 0 {
        // only parts of bundles or merged wires are new
        marks.changed.clone()
    } else {
        Vec::new()
    }
}

/// Is this something the user did (merely moving the pointer over the window is not)?
fn is_input(e: &egui::Event, button_down: bool) -> bool {
    use egui::Event as E;
    match e {
        E::PointerButton { .. } | E::MouseWheel { .. } | E::Zoom(_) | E::Touch { .. } => true,
        // assistive technology pressing something
        E::AccessKitActionRequest(_) => true,
        E::Key { pressed, .. } => *pressed,
        E::Text(_) | E::Paste(_) | E::Copy | E::Cut => true,
        E::PointerMoved(_) => button_down,
        _ => false,
    }
}

impl App {
    /// How long after the user's input an update leaves the camera alone.
    pub fn set_follow_quiet(&mut self, quiet: Duration) {
        self.quiet = quiet;
    }

    /// Listen for editor notifications in `dir` while a live session runs (see
    /// [`rtlv_cli::ipc`]); `None` (the default): do not.
    pub fn set_notify_dir(&mut self, dir: Option<PathBuf>) {
        self.notify_dir = dir;
    }

    /// The socket this viewer listens on.
    pub fn notify_socket(&self) -> Option<PathBuf> {
        let f = &self.live.as_ref()?.follow;
        f.listener.as_ref().map(Listener::socket)
    }

    /// The tops besides the configured ones, in a live session.
    pub fn tops(&self) -> Option<&Tops> {
        Some(&self.live.as_ref()?.follow.tops)
    }

    /// Names of the tops of the design on screen, in the order of `session.root`.
    pub fn root_names(&self) -> &[String] {
        &self.root_names
    }

    /// The Neovim server address last received from an editor.
    pub fn editor_server(&self) -> Option<&str> {
        self.open.received.as_deref()
    }

    /// Items of the current view marked as new by the latest update.
    pub fn new_marks(&self) -> &HashSet<Id> {
        &self.fresh
    }

    pub(super) fn touched(&mut self) {
        self.last_input = Some(Instant::now());
    }

    pub(super) fn note_input(&mut self, ctx: &egui::Context) {
        let any = ctx.input(|i| {
            let down = i.pointer.any_down();
            i.events.iter().any(|e| is_input(e, down))
        });
        if any {
            self.touched();
        }
    }

    /// May an update move the camera and the focus by itself (ADR-0009)?
    pub fn may_move(&self) -> bool {
        self.state.session.follow
            && self.last_input.is_none_or(|t| t.elapsed() >= self.quiet)
            && !self.canvas.is_dragging()
            && self.trace.is_none()
            && self.dialog.is_none()
            && self.confirm_delete.is_none()
            && !self.editor_open
            && !self.state.search.open
    }

    pub(super) fn listen(&self, ctx: &egui::Context) -> Follower {
        let mut f = Follower::default();
        if let Some(dir) = &self.notify_dir {
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            match Listener::start(dir, move |n| {
                let _ = tx.send(n);
                ctx.request_repaint();
            }) {
                Ok(l) => {
                    f.listener = Some(l);
                    f.notices = Some(rx);
                }
                Err(e) => eprintln!("rtlv: no editor notifications: {e}"),
            }
        }
        f
    }

    /// Take in what an editor said. It starts no build: the file watcher does that.
    pub fn editor_notice(&mut self, n: Notice) {
        if let Some(mut live) = self.live.take() {
            self.apply_notice(&mut live, n);
            self.live = Some(live);
        }
    }

    fn apply_notice(&mut self, live: &mut Live, n: Notice) {
        if let Some(s) = n.nvim_server.filter(|s| check_nvim_server(s).is_ok()) {
            self.open.received = Some(s);
        }
        let hint = Hint {
            file: canonical(&n.file),
            line: n.line,
        };
        if n.show {
            live.follow.wanted = Some(Wanted {
                hint,
                at: Instant::now(),
                told: false,
            });
            if let Some(c) = &self.ctx {
                c.send_viewport_cmd(egui::ViewportCommand::Focus);
                c.request_repaint();
            }
        } else {
            live.follow.hint = Some((hint, Instant::now()));
        }
    }

    pub(super) fn poll_notices(&mut self, live: &mut Live) {
        let got: Vec<Notice> = live
            .follow
            .notices
            .as_ref()
            .map_or_else(Vec::new, |rx| rx.try_iter().collect());
        for n in got {
            self.apply_notice(live, n);
        }
    }

    /// Show root `root`, module `path`.
    pub(super) fn go_to(&mut self, root: usize, path: NodePath) {
        let mut fx = Vec::new();
        if root != self.state.session.root {
            fx = self.state.update(Action::SwitchRoot(root));
        }
        if *self.state.focus() != path {
            fx.extend(self.state.update(Action::Dive(path)));
        }
        self.apply(fx);
    }

    /// Everything addressed by paths starts over with another top.
    pub(super) fn switch_root(&mut self) {
        let Some(design) = self.design().cloned() else {
            return;
        };
        self.cache = Default::default();
        self.close_trace();
        self.issues.forget();
        self.pending_jump = None;
        self.pending_net = None;
        self.pending_fly = None;
        self.preview = None;
        self.preview_req = None;
        self.clear_signal_selection();
        self.previews = Default::default();
        self.marked = None;
        self.expanded_text.clear();
        self.clear_new();
        self.view_epoch += 1;
        let conv = self
            .conventions
            .clone()
            .unwrap_or_else(|| self.editor.effective());
        let mut svc = Service::spawn(design, self.state.session.root, conv, self.ctx.clone());
        let s = &self.state.session;
        svc.send(crate::pipeline::Req::Options {
            raw: s.raw,
            show_globals: s.show_globals,
        });
        svc.send(crate::pipeline::Req::Expanded(self.expand_set()));
        svc.send(crate::pipeline::Req::Arrangement(
            self.arrangement().clone(),
        ));
        svc.send(crate::pipeline::Req::Groups(s.groups_expanded.clone()));
        svc.send(crate::pipeline::Req::Markers(s.markers));
        svc.send(crate::pipeline::Req::Sources(self.source_context(None)));
        if let Some(old) = &self.service {
            svc.set_hints(old.hints());
        }
        let before = self.service.replace(svc);
        std::thread::spawn(move || drop(before));
    }

    pub(super) fn clear_new(&mut self) {
        if !self.fresh.is_empty() {
            self.fresh.clear();
            self.canvas.mark_new(HashSet::new());
        }
    }

    pub(super) fn mark_fresh(&mut self, items: &[Id]) {
        self.fresh = items.iter().copied().collect();
        self.canvas.mark_new(self.fresh.clone());
    }

    /// Fulfil "show this module" and a pressed "Show" as soon as the view allows.
    pub(super) fn follow_requests(&mut self, live: &mut Live) {
        self.wanted_module(live);
        self.shown_chip(live);
    }

    fn wanted_module(&mut self, live: &mut Live) {
        let f = &mut live.follow;
        if f.wanted
            .as_ref()
            .is_some_and(|w| w.at.elapsed() > SHOW_LIFE)
        {
            f.wanted = None;
        }
        let Some(w) = &mut f.wanted else {
            return;
        };
        if self.dialog.is_some() || self.confirm_delete.is_some() {
            return;
        }
        let Some(design) = self.service.as_ref().map(|s| s.design().clone()) else {
            return;
        };
        let at = w
            .hint
            .line
            .and_then(|l| definition_at(&f.sources, &w.hint.file, l))
            .or_else(|| first_in(&f.sources, &w.hint.file));
        let s = &self.state.session;
        let found = at.and_then(|m| locate(&design, s.root, &s.focus, &m.def, &f.tops.extras));
        match found {
            Some((root, path)) => {
                f.wanted = None;
                self.touched();
                self.go_to(root, path);
            }
            None if !w.told => {
                w.told = true;
                let name = w.hint.file.file_name().map_or_else(
                    || w.hint.file.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                self.notice = Some(format!(
                    "no module of {name} is in the view yet: it is shown once a build has it \
                     (save a change; a new file must be added)"
                ));
            }
            None => {}
        }
    }

    pub fn chip(&self) -> Option<ChipInfo> {
        let c = self.live.as_ref()?.follow.chip.as_ref()?;
        let here = c.root == self.state.session.root && c.path == *self.state.focus();
        let n = c.update.changes.new_items();
        let items = format!("+{n} item{}", if n == 1 { "" } else { "s" });
        let label = &c.update.label;
        let text = if c.update.changes.whole_new {
            if here {
                return None;
            }
            format!("new module {label}")
        } else if n == 0 {
            format!("{label} changed")
        } else if here {
            items
        } else {
            format!("{items} in {label}")
        };
        Some(ChipInfo {
            text,
            module: label.clone(),
            new_items: n,
        })
    }

    /// The chip's "Show": go to the module it is about and frame what is new there.
    pub fn show_new(&mut self) {
        let Some(live) = &mut self.live else {
            return;
        };
        let Some(c) = &live.follow.chip else {
            return;
        };
        let (root, path) = (c.root, c.path.clone());
        live.follow.show_chip = true;
        self.touched();
        self.go_to(root, path);
        if let Some(mut live) = self.live.take() {
            self.shown_chip(&mut live);
            self.live = Some(live);
        }
    }

    pub fn dismiss_new(&mut self) {
        if let Some(l) = &mut self.live {
            l.follow.chip = None;
        }
    }

    fn shown_chip(&mut self, live: &mut Live) {
        if !live.follow.show_chip {
            return;
        }
        let Some(c) = &live.follow.chip else {
            live.follow.show_chip = false;
            return;
        };
        if c.root != self.state.session.root || c.path != *self.state.focus() {
            // the user went elsewhere before it arrived
            live.follow.show_chip = false;
            return;
        }
        let Some((_, sc)) = self.cache.scene.clone().filter(|s| s.0 == c.path) else {
            return;
        };
        live.follow.show_chip = false;
        if c.update.changes.whole_new {
            self.canvas.command(CanvasCmd::Fit);
            return;
        }
        let Some(marks) = sc.mark_changes(&c.update.changes) else {
            return;
        };
        let items = fresh_items(&marks);
        let around = marks.bounds;
        self.mark_fresh(&items);
        if items.is_empty() && around.is_none() {
            self.canvas.command(CanvasCmd::Fit);
        } else {
            self.canvas.frame(&Target { items, around });
        }
    }

    /// The chip, floating at the top of the canvas.
    pub(super) fn new_chip(&self, ui: &mut Ui, area: Rect, out: &mut Out) {
        let Some(info) = self.chip() else {
            return;
        };
        let t = &self.theme;
        let pos = area.center_top() + vec2(0.0, 12.0);
        floating(ui.ctx(), t, "new_chip", pos, Align2::CENTER_TOP, |ui| {
            ui.horizontal(|ui| {
                let text = RichText::new(&info.text);
                let rt = strong(ui, text.text(), 13.0);
                ui.add(egui::Label::new(rt).extend());
                if primary_button(ui, t, "Show", true).clicked() {
                    out.cmds.push(Cmd::Live(LiveAction::ShowNew));
                }
                let r = ui.small_button("\u{00d7}").on_hover_text("Dismiss");
                r.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, "Dismiss new items")
                });
                if r.clicked() {
                    out.cmds.push(Cmd::Live(LiveAction::DismissNew));
                }
            });
        });
    }
}
