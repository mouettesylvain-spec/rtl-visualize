//! Scripted runs of the windowed app (`--screenshot`, `--script`): wait for the design, act,
//! inject input, capture the window as PNG and report frame counts. Used to check the real
//! window on a machine where nobody can click.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, ViewportCommand, pos2};

use crate::app::{App, ConvTab, conventions_viewport};
use crate::canvas::{CanvasCmd, CanvasEvent};
use crate::editor::{EditorAction, Layer};
use crate::state::{Action, BuildState, ThemePref};

/// A step that never finishes aborts the run after this long.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
/// Settling lasts at least this long (chrome fades and scene morphs use wall-clock time).
const SETTLE_MIN: Duration = Duration::from_millis(600);

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Wait until the design is shown and nothing moves any more.
    Settle,
    Frames(u32),
    /// Click / double-click the item `port`, `inst` or `inst.port` of the focus module.
    Click(String),
    Dive(String),
    Up,
    Row(usize),
    /// Switch the trace highlight to include (or not) the downstream cone.
    Downstream(bool),
    Theme(ThemePref),
    /// Open / close the conventions window.
    Editor,
    /// Conventions window: its tab, the selected rule, the rule in the form, an unsaved change
    /// of its minimum, the answer to a conflict (`true`: keep), copy / move a rule, undo.
    ConvTab(ConvTab),
    ConvSelect(Layer, String),
    ConvEdit(Layer, String),
    ConvMin(usize),
    ConvResolve(bool),
    ConvCopy(Layer, String, Layer),
    ConvMove(Layer, String, Layer),
    ConvUndo,
    /// Draw the conventions window inside the main one (it can then be captured by `shot`).
    Embed(bool),
    /// Copy the first file over the second (no build is awaited; see `put`).
    CopyFile(PathBuf, PathBuf),
    Search(String),
    ExpandAll,
    /// Collapse every expanded bundle (View > collapse all).
    CollapseAll,
    /// Drag the named box or boundary tag by `(dx, dy)` logical pixels.
    Move(String, f32, f32),
    /// Ctrl-click the named item.
    CtrlClick(String),
    /// Shift-drag a box around the named items.
    BoxItems(Vec<String>),
    /// Shift-drag a box between two logical positions.
    BoxSelect(f32, f32, f32, f32),
    UndoLayout,
    ResetLayout,
    CreateBundle,
    Candidate(usize),
    SaveBundle(Layer),
    /// Preview / accept / dismiss the n-th suggestion on offer.
    Preview(usize),
    Accept(usize, Layer),
    Dismiss(usize),
    Select(String),
    /// Click the n-th merged "N signals" wire of the focus module.
    Merged(usize),
    /// Press the button with this accessible name in the info panel, by key
    /// (`param NAME`).
    Unfold(String),
    Fit,
    /// Save: copy the first file over the second, wait for the build it causes (live
    /// sessions) and report how long that took.
    Put(PathBuf, PathBuf),
    ShowAnyway,
    /// Switch "Follow edits".
    Follow(bool),
    /// The "Show" button of the new-items chip.
    ShowNew,
    /// Show the top with this name.
    Top(String),
    /// The testbench view; the test picker; show a component (full path); back to RTL.
    Testbench,
    Test(String),
    Component(String),
    Rtl,
    /// Add the first file that is not in the filelist.
    AddFile,
    Problems,
    Fullscreen(bool),
    Maximize(bool),
    /// Click the wire, rail or stub of this net of the focus module.
    Net(String),
    /// The signal panel: the drivers-and-loads tab, the member shown, follow / open the n-th
    /// code entry.
    Rows(bool),
    Member(usize),
    Code(usize),
    OpenCode(usize),
    /// The Issues list: `None` closes it, else whether it covers the whole design.
    Issues(Option<bool>),
    /// Go to the first listed issue with this name.
    Issue(String),
    /// Switch the unconnected markers.
    Markers,
    /// Expand / collapse the instance group of the focus module with this label or id.
    Group(String),
    /// Make a user group of these instances of the focus module.
    GroupSel(Vec<String>),
    /// Ungroup the group with this label or id.
    Ungroup(String),
    /// Rest the pointer on the named item.
    Hover(String),
    /// Raw input at logical positions.
    Pointer(f32, f32),
    Mouse(f32, f32),
    Drag(f32, f32, f32, f32),
    Wheel(f32, f32, f32),
    Press(Key),
    /// Count the frames drawn during this many milliseconds without asking for any.
    Idle(u64),
    Report,
    Shot(PathBuf),
}

fn numbers<const N: usize>(s: &str) -> Result<[f32; N], String> {
    let v: Vec<f32> = s
        .split(',')
        .map(|x| x.trim().parse().map_err(|_| format!("bad number `{x}`")))
        .collect::<Result<_, _>>()?;
    v.try_into().map_err(|_| format!("`{s}` needs {N} numbers"))
}

fn rule_of(s: &str) -> Result<(Layer, String), String> {
    let (l, n) = s.split_once(':').ok_or("LAYER:NAME")?;
    Ok((any_layer(l)?, n.to_owned()))
}

fn any_layer(s: &str) -> Result<Layer, String> {
    match s {
        "preset" => Ok(Layer::Preset),
        s => layer(s),
    }
}

fn transfer(s: &str) -> Result<(Layer, String, Layer), String> {
    let (rule, to) = s.rsplit_once(':').ok_or("LAYER:NAME:TO")?;
    let (from, name) = rule_of(rule)?;
    Ok((from, name, layer(to)?))
}

fn layer(s: &str) -> Result<Layer, String> {
    match s {
        "user" => Ok(Layer::User),
        "workspace" => Ok(Layer::Workspace),
        l => Err(format!("unknown layer `{l}`")),
    }
}

/// Parse `step[=value];step[=value];…`. Every step that changes the view is followed by a
/// settle.
pub fn parse_script(text: &str) -> Result<Vec<Step>, String> {
    let mut out = vec![Step::Settle];
    for part in text.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, v) = part.split_once('=').unwrap_or((part, ""));
        let need = || {
            if v.is_empty() {
                Err(format!("step `{name}` needs a value"))
            } else {
                Ok(v.to_owned())
            }
        };
        let step = match name {
            "settle" => Step::Settle,
            "frames" => Step::Frames(numbers::<1>(&need()?)?[0] as u32),
            "click" => Step::Click(need()?),
            "dive" => Step::Dive(need()?),
            "up" => Step::Up,
            "row" => Step::Row(numbers::<1>(&need()?)?[0] as usize),
            "downstream" => Step::Downstream(need()? == "on"),
            "theme" => Step::Theme(match need()?.as_str() {
                "light" => ThemePref::Light,
                "dark" => ThemePref::Dark,
                "system" => ThemePref::System,
                t => return Err(format!("unknown theme `{t}`")),
            }),
            "editor" => Step::Editor,
            "convtab" => {
                let v = need()?;
                Step::ConvTab(
                    ConvTab::ALL
                        .into_iter()
                        .find(|t| {
                            t.label()
                                .split(' ')
                                .next()
                                .unwrap_or("")
                                .eq_ignore_ascii_case(&v)
                        })
                        .ok_or_else(|| format!("unknown tab `{v}`"))?,
                )
            }
            "convselect" => {
                let (l, n) = rule_of(&need()?)?;
                Step::ConvSelect(l, n)
            }
            "convedit" => {
                let (l, n) = rule_of(&need()?)?;
                Step::ConvEdit(l, n)
            }
            "convmin" => Step::ConvMin(numbers::<1>(&need()?)?[0] as usize),
            "convresolve" => Step::ConvResolve(need()? == "mine"),
            "convcopy" => {
                let (a, n, b) = transfer(&need()?)?;
                Step::ConvCopy(a, n, b)
            }
            "convmove" => {
                let (a, n, b) = transfer(&need()?)?;
                Step::ConvMove(a, n, b)
            }
            "convundo" => Step::ConvUndo,
            "embed" => Step::Embed(need()? == "on"),
            "copyfile" => {
                let v = need()?;
                let (from, to) = v.split_once(',').ok_or("copyfile=FROM,TO")?;
                Step::CopyFile(from.into(), to.into())
            }
            "search" => Step::Search(need()?),
            "expand" => Step::ExpandAll,
            "collapse" => Step::CollapseAll,
            "move" => {
                let v = need()?;
                let (name, d) = v.split_once(',').ok_or("move=NAME,DX,DY")?;
                let [x, y] = numbers(d)?;
                Step::Move(name.to_owned(), x, y)
            }
            "ctrlclick" => Step::CtrlClick(need()?),
            "boxitems" => Step::BoxItems(need()?.split(',').map(str::to_owned).collect()),
            "boxselect" => {
                let [a, b, c, d] = numbers(&need()?)?;
                Step::BoxSelect(a, b, c, d)
            }
            "undo" => Step::UndoLayout,
            "reset" => Step::ResetLayout,
            "bundle" => Step::CreateBundle,
            "candidate" => Step::Candidate(numbers::<1>(&need()?)?[0] as usize),
            "save" => Step::SaveBundle(layer(&need()?)?),
            "preview" => Step::Preview(numbers::<1>(&need()?)?[0] as usize),
            "accept" => {
                let v = need()?;
                let (i, l) = v.split_once(',').ok_or("accept=N,user|workspace")?;
                Step::Accept(numbers::<1>(i)?[0] as usize, layer(l)?)
            }
            "dismiss" => Step::Dismiss(numbers::<1>(&need()?)?[0] as usize),
            "select" => Step::Select(need()?),
            "merged" => Step::Merged(numbers::<1>(&need()?)?[0] as usize),
            "unfold" => Step::Unfold(need()?),
            "fit" => Step::Fit,
            "put" => {
                let v = need()?;
                let (from, to) = v.split_once(',').ok_or("put=FROM,TO")?;
                Step::Put(from.into(), to.into())
            }
            "showanyway" => Step::ShowAnyway,
            "follow" => Step::Follow(need()? == "on"),
            "chip" => Step::ShowNew,
            "top" => Step::Top(need()?),
            "testbench" => Step::Testbench,
            "test" => Step::Test(need()?),
            "component" => Step::Component(need()?),
            "rtl" => Step::Rtl,
            "addfile" => Step::AddFile,
            "problems" => Step::Problems,
            "fullscreen" => Step::Fullscreen(true),
            "maximize" => Step::Maximize(true),
            "windowed" => {
                out.push(Step::Fullscreen(false));
                Step::Maximize(false)
            }
            "net" => Step::Net(need()?),
            "rows" => Step::Rows(need()? == "on"),
            "member" => Step::Member(numbers::<1>(&need()?)?[0] as usize),
            "code" => Step::Code(numbers::<1>(&need()?)?[0] as usize),
            "opencode" => Step::OpenCode(numbers::<1>(&need()?)?[0] as usize),
            "issues" => Step::Issues(match need()?.as_str() {
                "module" => Some(false),
                "design" => Some(true),
                "off" => None,
                v => return Err(format!("issues=module|design|off, not `{v}`")),
            }),
            "issue" => Step::Issue(need()?),
            "markers" => Step::Markers,
            "group" => Step::Group(need()?),
            "groupsel" => Step::GroupSel(
                need()?
                    .split(',')
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty())
                    .collect(),
            ),
            "ungroup" => Step::Ungroup(need()?),
            "hover" => Step::Hover(need()?),
            "pointer" => {
                let [x, y] = numbers(&need()?)?;
                Step::Pointer(x, y)
            }
            "mouse" => {
                let [x, y] = numbers(&need()?)?;
                Step::Mouse(x, y)
            }
            "drag" => {
                let [a, b, c, d] = numbers(&need()?)?;
                Step::Drag(a, b, c, d)
            }
            "wheel" => {
                let [x, y, d] = numbers(&need()?)?;
                Step::Wheel(x, y, d)
            }
            "key" => Step::Press(Key::from_name(&need()?).ok_or("unknown key")?),
            "idle" => Step::Idle(numbers::<1>(&need()?)?[0] as u64),
            "report" => Step::Report,
            "shot" => Step::Shot(need()?.into()),
            _ => return Err(format!("unknown step `{name}`")),
        };
        let passive = matches!(
            step,
            Step::Settle | Step::Frames(_) | Step::Idle(_) | Step::Report | Step::Shot(_)
        );
        out.push(step);
        if !passive {
            out.push(Step::Settle);
        }
    }
    Ok(out)
}

/// Write an RGBA image as PNG.
pub fn save_png(path: &Path, size: [usize; 2], rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), size[0] as u32, size[1] as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Best);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(rgba).map_err(|e| e.to_string())
}

/// The app plus the script that drives it.
pub struct Driven {
    app: App,
    steps: VecDeque<Step>,
    /// Input to inject, one batch per frame, with the modifiers held.
    input: VecDeque<(Vec<Event>, Modifiers)>,
    started: Instant,
    frames: u64,
    waited: u32,
    calm: u32,
    idle_from: Option<u64>,
    shot_asked: bool,
    /// Builds and swaps seen when the running `put` step saved.
    saved: Option<(usize, usize)>,
}

impl Driven {
    pub fn new(app: App, steps: Vec<Step>) -> Driven {
        Driven {
            app,
            steps: steps.into(),
            input: VecDeque::new(),
            started: Instant::now(),
            frames: 0,
            waited: 0,
            calm: 0,
            idle_from: None,
            shot_asked: false,
            saved: None,
        }
    }

    fn next(&mut self) {
        self.steps.pop_front();
        self.started = Instant::now();
        self.waited = 0;
        self.calm = 0;
        self.idle_from = None;
        self.shot_asked = false;
        self.saved = None;
    }

    fn click_item(&mut self, name: &str, double: bool) {
        match self.app.find_item(name) {
            Some(id) => self.app.inject_canvas_event(if double {
                CanvasEvent::DoubleClick(id)
            } else {
                CanvasEvent::Click(id)
            }),
            None => eprintln!("rtlv: script: no item `{name}` in the focus module"),
        }
    }

    fn pointer(&mut self, path: &[Pos2], press: bool) {
        self.pointer_with(path, press, Modifiers::NONE);
    }

    fn pointer_with(&mut self, path: &[Pos2], press: bool, modifiers: Modifiers) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        let mut push = |e: Event| self.input.push_back((vec![e], modifiers));
        push(Event::PointerMoved(path[0]));
        if press {
            push(button(path[0], true));
            for p in &path[1..] {
                push(Event::PointerMoved(*p));
            }
            push(button(path[path.len() - 1], false));
        }
    }

    fn item(&self, name: &str) -> Option<egui::Rect> {
        let r = self.app.item_screen_rect(name);
        if r.is_none() {
            eprintln!("rtlv: script: no item `{name}` on screen");
        }
        r
    }

    fn drag(&mut self, from: Pos2, to: Pos2, modifiers: Modifiers) {
        let path: Vec<Pos2> = (0..=8).map(|k| from.lerp(to, k as f32 / 8.0)).collect();
        self.pointer_with(&path, true, modifiers);
    }

    fn suggestion(&self, i: usize) -> Option<crate::app::SuggestionRef> {
        let rows = self.app.suggestion_rows();
        let r = rows.get(i);
        if r.is_none() {
            eprintln!("rtlv: script: no suggestion #{i} ({} on offer)", rows.len());
        }
        r.map(|r| (self.app.info_path(), r.suggestion.fingerprint.clone()))
    }

    fn step(&mut self, ctx: &egui::Context) {
        let Some(step) = self.steps.front().cloned() else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        if self.started.elapsed() > STEP_TIMEOUT {
            eprintln!("rtlv: script: step {step:?} timed out");
            std::process::exit(1);
        }
        if !self.input.is_empty() {
            ctx.request_repaint();
            return;
        }
        match step {
            Step::Settle => {
                // a live session goes on after a failed first build: that is a settled view too
                let mut waiting = false;
                if let BuildState::Failed { message, .. } = &self.app.state.build {
                    let Some(live) = self.app.live_info() else {
                        eprintln!("rtlv: script: build failed: {message}");
                        std::process::exit(1);
                    };
                    waiting = !live.building;
                }
                let moving = self.app.view_info().is_some_and(|v| v.animating);
                self.calm = if (self.app.is_ready() || waiting) && !moving {
                    self.calm + 1
                } else {
                    0
                };
                if self.calm >= 4 && self.started.elapsed() >= SETTLE_MIN {
                    self.next();
                }
            }
            Step::Frames(n) => {
                self.waited += 1;
                if self.waited >= n {
                    self.next();
                }
            }
            Step::Idle(ms) => {
                let span = Duration::from_millis(ms);
                match self.idle_from {
                    None => {
                        self.idle_from = Some(self.frames);
                        self.started = Instant::now();
                        ctx.request_repaint_after(span);
                    }
                    Some(from) if self.started.elapsed() >= span => {
                        println!(
                            "idle: {} frames drawn in {ms} ms (1 = only the wake-up)",
                            self.frames - from
                        );
                        self.next();
                        ctx.request_repaint();
                    }
                    Some(_) => ctx.request_repaint_after(span - self.started.elapsed().min(span)),
                }
                return; // must not ask for frames
            }
            Step::Put(from, to) => match (self.saved, self.app.live_info()) {
                (_, None) => {
                    eprintln!("rtlv: script: `put` needs a live session");
                    std::process::exit(1);
                }
                (None, Some(i)) => {
                    if let Err(e) = std::fs::copy(&from, &to) {
                        eprintln!("rtlv: script: cannot copy to {}: {e}", to.display());
                        std::process::exit(1);
                    }
                    self.saved = Some((i.builds, i.swaps));
                    self.started = Instant::now();
                }
                (Some((builds, swaps)), Some(i)) => {
                    if i.builds > builds && !i.building && !i.pending {
                        println!(
                            "live: save of {} handled in {} ms: {}, errors/warnings {}, held {:?}, failure {:?}",
                            to.display(),
                            self.started.elapsed().as_millis(),
                            if i.swaps > swaps {
                                "view updated"
                            } else {
                                "view kept"
                            },
                            i.diagnostics.len(),
                            i.held,
                            i.failure
                        );
                        self.next();
                    }
                }
            },
            Step::Report => {
                let (screen, ppp, inner, full) = ctx.input(|i| {
                    (
                        i.screen_rect(),
                        i.pixels_per_point(),
                        i.viewport().inner_rect,
                        i.viewport().fullscreen,
                    )
                });
                println!(
                    "report: frame {} screen {:?} ppp {ppp} inner {inner:?} fullscreen {full:?}\n\
                     report: canvas {:?}\nreport: hud {}\nreport: selected {:?}\n\
                     report: notice {:?}",
                    self.frames,
                    screen.size(),
                    self.app.view_info(),
                    self.app.hud(),
                    self.app.selected_signals(),
                    self.app.notice
                );
                let conv = ctx.input(|i| {
                    i.raw
                        .viewports
                        .get(&conventions_viewport())
                        .map(|v| (v.title.clone(), v.inner_rect, v.focused))
                });
                println!(
                    "report: conventions open {} embedded {} window {conv:?} conflict {:?}",
                    self.app.editor_open,
                    ctx.embed_viewports(),
                    self.app.form_conflict()
                );
                println!(
                    "report: focus {:?} selection {:?} info {:?}",
                    self.app.state.focus(),
                    self.app.state.selection(),
                    self.app.info_rect.map(|r| r.width())
                );
                if let Some(t) = self.app.tops() {
                    println!(
                        "report: tops {:?} orphans {:?} dropped {:?}",
                        self.app.root_names(),
                        t.orphans,
                        t.dropped
                    );
                }
                println!(
                    "report: chip {:?} new marks {} socket {:?} editor server {:?}",
                    self.app.chip(),
                    self.app.new_marks().len(),
                    self.app.notify_socket(),
                    self.app.editor_server()
                );
                for g in self.app.groups() {
                    println!(
                        "report: group {} `{}` ×{} {} expanded {}",
                        g.id,
                        g.label,
                        g.insts.len(),
                        g.def,
                        g.expanded
                    );
                }
                for (i, r) in self.app.suggestion_rows().iter().enumerate().take(12) {
                    println!("report: suggestion {i} {} {:?}", r.suggestion.name, r.names);
                }
                if let Some(d) = &self.app.dialog {
                    println!(
                        "report: dialog `{}` {:?}",
                        d.name,
                        d.candidate()
                            .map(|c| (c.form, c.extras.len(), c.misses.len()))
                    );
                }
                self.next();
            }
            Step::Shot(path) => {
                let image = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                match image {
                    Some(img) if self.shot_asked => {
                        let rgba: Vec<u8> = img
                            .pixels
                            .iter()
                            .flat_map(|c| [c.r(), c.g(), c.b(), 255])
                            .collect();
                        match save_png(&path, img.size, &rgba) {
                            Ok(()) => println!(
                                "screenshot: {} ({}x{})",
                                path.display(),
                                img.size[0],
                                img.size[1]
                            ),
                            Err(e) => {
                                eprintln!("rtlv: cannot save {}: {e}", path.display());
                                std::process::exit(1);
                            }
                        }
                        self.next();
                    }
                    _ if !self.shot_asked => {
                        self.shot_asked = true;
                        ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
                    }
                    _ => {}
                }
            }
            other => {
                match other {
                    Step::Click(n) => self.click_item(&n, false),
                    Step::Dive(n) => self.click_item(&n, true),
                    Step::Up => self.app.dispatch(Action::Up),
                    Step::Row(i) => self.app.activate_trace_row(i),
                    Step::Downstream(on) => self.app.set_trace_downstream(on),
                    Step::Theme(t) => self.app.dispatch(Action::SetTheme(t)),
                    Step::Editor => {
                        let open = !self.app.editor_open;
                        self.app.set_editor_open(open);
                    }
                    Step::ConvTab(t) => self.app.set_conventions_tab(t),
                    Step::ConvSelect(l, n) => self.app.select_rule(l, &n),
                    Step::ConvEdit(l, n) => self.app.edit_rule(l, &n),
                    Step::ConvMin(n) => self.app.form.min_members = n,
                    Step::ConvResolve(keep) => self.app.resolve_conflict(keep),
                    Step::ConvCopy(from, name, to) => {
                        let a = EditorAction::Copy {
                            from,
                            name,
                            to,
                            replace: false,
                        };
                        if let Err(e) = self.app.editor_action(a) {
                            eprintln!("rtlv: script: {e}");
                        }
                    }
                    Step::ConvMove(from, name, to) => {
                        let a = EditorAction::Move {
                            from,
                            name,
                            to,
                            replace: false,
                        };
                        if let Err(e) = self.app.editor_action(a) {
                            eprintln!("rtlv: script: {e}");
                        }
                    }
                    Step::ConvUndo => self.app.undo_conventions(),
                    Step::Embed(on) => ctx.set_embed_viewports(on),
                    Step::CopyFile(from, to) => {
                        if let Err(e) = std::fs::copy(&from, &to) {
                            eprintln!("rtlv: script: cannot copy to {}: {e}", to.display());
                            std::process::exit(1);
                        }
                    }
                    Step::Search(q) => {
                        self.app.dispatch(Action::OpenSearch);
                        self.app.dispatch(Action::SetSearchQuery(q));
                    }
                    Step::ExpandAll => self.app.expand_all_bundles(),
                    Step::CollapseAll => self.app.dispatch(Action::CollapseAllBundles),
                    Step::Follow(on) => {
                        if self.app.state.session.follow != on {
                            self.app.dispatch(Action::ToggleFollow);
                        }
                    }
                    Step::ShowNew => self.app.show_new(),
                    Step::Top(name) => {
                        match self.app.root_names().iter().position(|n| *n == name) {
                            Some(i) => self.app.dispatch(Action::SwitchRoot(i)),
                            None => eprintln!("rtlv: script: no top `{name}`"),
                        }
                    }
                    Step::Testbench => self.app.show_testbench(),
                    Step::Test(t) => self.app.choose_test(&t),
                    Step::Component(p) => self.app.tb_reveal(&p),
                    Step::Rtl => self.app.leave_testbench(),
                    Step::Fullscreen(b) => {
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(b));
                    }
                    Step::Maximize(b) => ctx.send_viewport_cmd(ViewportCommand::Maximized(b)),
                    Step::Net(n) => match self.app.net_item(&n) {
                        Some(id) => self.app.inject_canvas_event(CanvasEvent::Click(id)),
                        None => eprintln!("rtlv: script: no net `{n}` in the view"),
                    },
                    Step::Rows(on) => self.app.dispatch(Action::SetTraceRows(on)),
                    Step::Member(i) => self.app.pick_member(i),
                    Step::Code(i) => self.app.activate_code_entry(i),
                    Step::OpenCode(i) => match self.app.code().and_then(|c| c.entry(i)).cloned() {
                        Some(e) => self.app.open_in_editor(&e.file, e.line, e.col),
                        None => eprintln!("rtlv: script: no code entry #{i}"),
                    },
                    Step::Issues(scope) => {
                        self.app.show_issues(scope.is_some());
                        self.app.set_issue_scope(scope == Some(true));
                    }
                    Step::Issue(n) => {
                        let lists = [
                            self.app.module_issues().map(|m| &m.issues),
                            self.app.design_issues().map(|d| &d.issues),
                        ];
                        let found = lists
                            .into_iter()
                            .flatten()
                            .flatten()
                            .find(|i| i.name == n)
                            .cloned();
                        match found {
                            Some(i) => self.app.focus_issue(i),
                            None => eprintln!("rtlv: script: no issue `{n}` listed"),
                        }
                    }
                    Step::Markers => self.app.dispatch(Action::ToggleMarkers),
                    Step::Group(g) => {
                        if !self.app.toggle_group(&g) {
                            eprintln!(
                                "rtlv: script: no group `{g}` in the focus module (groups: {:?})",
                                self.app
                                    .groups()
                                    .iter()
                                    .map(|g| format!("{} {}", g.id, g.label))
                                    .collect::<Vec<_>>()
                            );
                        }
                    }
                    Step::GroupSel(names) => {
                        if self.app.group_instances(&names, None).is_none() {
                            eprintln!("rtlv: script: cannot group {names:?}");
                        }
                    }
                    Step::Ungroup(g) => match self.app.find_group(&g).map(|g| g.id) {
                        Some(id) => {
                            self.app.ungroup(&id);
                        }
                        None => eprintln!("rtlv: script: no group `{g}` in the focus module"),
                    },
                    Step::Hover(n) => {
                        if let Some(r) = self.item(&n) {
                            self.pointer(&[r.center() - egui::vec2(3.0, 0.0), r.center()], false);
                        }
                    }
                    Step::Pointer(x, y) => self.pointer(&[pos2(x, y)], false),
                    Step::Mouse(x, y) => self.pointer(&[pos2(x, y)], true),
                    Step::Drag(a, b, c, d) => self.drag(pos2(a, b), pos2(c, d), Modifiers::NONE),
                    Step::Move(n, dx, dy) => {
                        if let Some(r) = self.item(&n) {
                            // grab a box by its header, a tag by its middle
                            let grab = pos2(r.center().x, r.top() + (r.height() * 0.5).min(8.0));
                            self.drag(grab, grab + egui::vec2(dx, dy), Modifiers::NONE);
                        }
                    }
                    Step::CtrlClick(n) => {
                        if let Some(r) = self.item(&n) {
                            let m = Modifiers {
                                ctrl: true,
                                command: true,
                                ..Modifiers::NONE
                            };
                            self.pointer_with(&[r.center()], true, m);
                        }
                    }
                    Step::BoxItems(names) => {
                        let mut area: Option<egui::Rect> = None;
                        for n in &names {
                            if let Some(r) = self.item(n) {
                                let c =
                                    egui::Rect::from_center_size(r.center(), egui::vec2(2.0, 2.0));
                                area = Some(area.map_or(c, |a| a.union(c)));
                            }
                        }
                        if let Some(a) = area {
                            let a = a.expand(2.0);
                            self.drag(a.min, a.max, Modifiers::SHIFT);
                        }
                    }
                    Step::BoxSelect(a, b, c, d) => {
                        self.drag(pos2(a, b), pos2(c, d), Modifiers::SHIFT)
                    }
                    Step::UndoLayout => self.app.undo_layout(),
                    Step::ResetLayout => self.app.reset_layout(),
                    Step::CreateBundle => self.app.open_bundle_dialog(),
                    Step::Candidate(i) => self.app.choose_candidate(i),
                    Step::SaveBundle(l) => self.app.save_bundle(l),
                    Step::Preview(i) => {
                        if let Some(s) = self.suggestion(i) {
                            self.app.preview_suggestion(s);
                        }
                    }
                    Step::Accept(i, l) => {
                        if let Some(s) = self.suggestion(i) {
                            self.app.accept_suggestion(&s, l);
                        }
                    }
                    Step::Dismiss(i) => {
                        if let Some(s) = self.suggestion(i) {
                            self.app.dismiss_suggestion(&s.1);
                        }
                    }
                    Step::Select(n) => self.click_item(&n, false),
                    Step::Merged(n) => match self.app.merged_wire(n) {
                        Some(id) => self.app.inject_canvas_event(CanvasEvent::Click(id)),
                        None => eprintln!("rtlv: script: no merged wire #{n}"),
                    },
                    Step::Unfold(k) => self.app.toggle_long(&k),
                    Step::Fit => self.app.inject_canvas_command(CanvasCmd::Fit),
                    Step::ShowAnyway => self.app.show_anyway(),
                    Step::AddFile => {
                        match self
                            .app
                            .live_info()
                            .and_then(|i| i.unlisted.first().cloned())
                        {
                            Some(f) => self.app.add_file_for_session(f),
                            None => eprintln!("rtlv: script: no unlisted file"),
                        }
                    }
                    Step::Problems => self.app.toggle_problems(),
                    Step::Wheel(x, y, d) => {
                        self.pointer(&[pos2(x, y)], false);
                        let wheel = Event::MouseWheel {
                            unit: MouseWheelUnit::Line,
                            delta: egui::vec2(0.0, d),
                            modifiers: Modifiers::NONE,
                        };
                        self.input.push_back((vec![wheel], Modifiers::NONE));
                    }
                    Step::Press(key) => {
                        for pressed in [true, false] {
                            let event = Event::Key {
                                key,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers: Modifiers::NONE,
                            };
                            self.input.push_back((vec![event], Modifiers::NONE));
                        }
                    }
                    _ => unreachable!("handled above"),
                }
                self.next();
            }
        }
        ctx.request_repaint();
    }
}

impl eframe::App for Driven {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some((batch, modifiers)) = self.input.pop_front() {
            raw.modifiers = modifiers;
            raw.events.extend(batch);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frames += 1;
        self.app.ui(ctx);
        self.step(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_parsing() {
        let s = parse_script("dive=u_core; theme=light;idle=500;shot=a/b.png").unwrap();
        assert_eq!(
            s,
            vec![
                Step::Settle,
                Step::Dive("u_core".into()),
                Step::Settle,
                Step::Theme(ThemePref::Light),
                Step::Settle,
                Step::Idle(500),
                Step::Shot("a/b.png".into()),
            ]
        );
        assert_eq!(parse_script("").unwrap(), vec![Step::Settle]);
        assert_eq!(
            parse_script("put=a/x.sv,b/y.sv").unwrap()[1],
            Step::Put("a/x.sv".into(), "b/y.sv".into())
        );
        assert!(parse_script("put=a").is_err());
        assert!(matches!(
            parse_script("showanyway").unwrap()[1],
            Step::ShowAnyway
        ));
        assert!(parse_script("bogus").is_err());
        assert!(parse_script("dive").is_err());
        assert!(parse_script("drag=1,2").is_err());
        assert!(matches!(
            parse_script("key=F11").unwrap()[1],
            Step::Press(Key::F11)
        ));
        let s = parse_script("group=rvfi_csr_*;groupsel=u_a, u_b,;ungroup=user:group").unwrap();
        assert_eq!(s[1], Step::Group("rvfi_csr_*".into()));
        assert_eq!(s[3], Step::GroupSel(vec!["u_a".into(), "u_b".into()]));
        assert_eq!(s[5], Step::Ungroup("user:group".into()));
        assert!(parse_script("group").is_err() && parse_script("groupsel=").is_err());
        let s = parse_script("expand;collapse").unwrap();
        assert_eq!(
            &s[1..],
            [
                Step::ExpandAll,
                Step::Settle,
                Step::CollapseAll,
                Step::Settle
            ]
        );
    }

    #[test]
    fn png_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x/a.png");
        save_png(&p, [2, 1], &[255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        let dec = png::Decoder::new(std::fs::File::open(&p).unwrap());
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&buf[..4], &[255, 0, 0, 255]);
    }
}
