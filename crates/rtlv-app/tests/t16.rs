//! T16: update on save. Real slang on scratch copies (skipped without slang); the real watcher,
//! build threads and app, run frame by frame. Nothing here touches the user's configuration
//! directory or starts a real editor.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::{App, LiveInfo};
use rtlv_app::canvas::{CanvasCmd, CanvasEvent, FakeCanvas, FakeState, RenderCanvas};
use rtlv_app::pipeline::{Source, TraceResult};
use rtlv_app::state::{Action, BuildState, NodePath, Session};
use rtlv_db::{Design, ModuleDb};
use rtlv_frontend::SlangRunner;

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

const LEAF: &str = "module leaf (input logic a, output logic y);\n  assign y = a;\nendmodule\n";
const PKG: &str = "package p;\n  localparam int W = 4;\nendpackage\n";
const MID: &str = "module mid (input logic a, output logic y, output logic [p::W-1:0] bus);\n  logic t;\n  leaf l0 (.a(a), .y(t));\n  leaf l1 (.a(t), .y(y));\n  assign bus = '0;\nendmodule\n";

/// A top with `body` between its header and `endmodule`.
fn top(body: &str) -> String {
    format!(
        "module top (input logic a, output logic y, output logic [p::W-1:0] bus);\n{body}\nendmodule\n"
    )
}

const TWO: &str = "  logic w;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(y));";
const THREE: &str = "  logic w, w2;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(w2));\n  leaf u2 (.a(w2), .y(y));";

struct Work {
    dir: tempfile::TempDir,
}

impl Work {
    fn new(body: &str) -> Work {
        let w = Work {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(w.path("src")).unwrap();
        w.write("p.sv", PKG);
        w.write("leaf.sv", LEAF);
        w.write("mid.sv", MID);
        w.write("top.sv", &top(body));
        w
    }
    fn path(&self, n: &str) -> PathBuf {
        match n {
            "cache" | "src" | "conf" => self.dir.path().join(n),
            _ => self.dir.path().join("src").join(n),
        }
    }
    fn write(&self, n: &str, text: &str) {
        std::fs::write(self.path(n), text).unwrap();
    }
    fn set_top(&self, body: &str) {
        self.write("top.sv", &top(body));
    }
    fn source(&self) -> Source {
        Source::Sv {
            files: ["p.sv", "leaf.sv", "mid.sv", "top.sv"]
                .map(|f| self.path(f))
                .to_vec(),
            filelists: Vec::new(),
            incdirs: Vec::new(),
            defines: Vec::new(),
            top: "top".into(),
            cache: self.path("cache"),
        }
    }
}

struct Rig {
    h: Harness<'static, App>,
    fake: Arc<Mutex<FakeState>>,
}

fn rig_of(app: App, fake: Arc<Mutex<FakeState>>) -> Rig {
    let h = Harness::builder()
        .with_size(vec2(1500.0, 1000.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    Rig { h, fake }
}

fn rig() -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    rig_of(App::new(Box::new(canvas), Session::default(), None), fake)
}

/// A rig that has built `w` and shows it.
fn live(w: &Work) -> Rig {
    let mut r = rig();
    r.start(w.source());
    r.ready();
    r
}

impl Rig {
    fn app(&self) -> &App {
        self.h.state()
    }
    fn app_mut(&mut self) -> &mut App {
        self.h.state_mut()
    }
    fn info(&self) -> LiveInfo {
        self.app().live_info().expect("a live session")
    }
    fn start(&mut self, s: Source) {
        let ctx = self.h.ctx.clone();
        self.app_mut().start(&ctx, s);
    }
    fn frame(&mut self) {
        self.h.step();
        std::thread::sleep(Duration::from_millis(2));
    }
    /// Run frames until `done`, calling `check` after each.
    fn until_checking(
        &mut self,
        what: &str,
        mut check: impl FnMut(&mut Rig),
        done: impl Fn(&Rig) -> bool,
    ) {
        let t = Instant::now();
        loop {
            self.frame();
            check(self);
            if done(self) {
                return;
            }
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "timed out waiting for {what}: {:?} {:?} notice {:?}",
                self.app().state.build,
                self.app().live_info(),
                self.app().notice
            );
        }
    }
    fn until(&mut self, what: &str, done: impl Fn(&Rig) -> bool) {
        self.until_checking(what, |_| {}, done);
    }
    fn ready(&mut self) {
        self.until("the view", |r| r.app().is_ready() && !r.info().building);
        self.frames(5);
    }
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
            self.app_mut().settle(Duration::from_secs(10));
        }
    }
    fn run_for(&mut self, ms: u64) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(ms) {
            self.frame();
        }
    }
    /// Wait for the next version to be on screen, checking every frame that nothing blanks.
    fn swapped(&mut self, after: usize) {
        let mut shows = self.fake.lock().unwrap().shows;
        self.until_checking(
            "a swap",
            move |r| {
                r.assert_filled();
                let now = r.fake.lock().unwrap().shows;
                assert!(now > shows, "a frame without the canvas");
                shows = now;
            },
            move |r| r.info().swaps > after && !r.info().pending,
        );
        self.frames(3);
        self.assert_filled();
    }
    fn assert_filled(&self) {
        let a = self.app();
        assert!(
            matches!(a.state.build, BuildState::Ready(_)),
            "{:?}",
            a.state.build
        );
        assert!(a.current_scene().is_some(), "no scene");
        let p = a.info_path();
        assert!(a.info_for(&p).is_some(), "info blanked for {p:?}");
        assert!(a.bundles_for(&p).is_some(), "bundles blanked");
        assert!(a.cached_children(&Vec::new()).is_some(), "tree blanked");
        assert!(self.h.query_by_label("loading…").is_none());
    }
    fn has(&self, item: &str) -> bool {
        self.app().find_item(item).is_some()
    }
    /// Instance index of `name` below the node `at`.
    fn child(&mut self, at: &NodePath, name: &str) -> NodePath {
        let rows = self.app().cached_children(at).expect("children loaded");
        let i = rows
            .as_ref()
            .unwrap()
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no child {name}"))
            .inst;
        let mut p = at.clone();
        p.push(i);
        p
    }
    fn shown_db(&self) -> Arc<ModuleDb> {
        let a = self.app();
        let d: &Arc<Design> = a.design().unwrap();
        let sc = &a.current_scene().unwrap().1;
        let key = d.module_chain(&sc.hier).unwrap().pop().unwrap().unwrap();
        d.module(&key).unwrap()
    }
    fn instances(&self) -> Vec<String> {
        let db = self.shown_db();
        db.instances
            .iter()
            .map(|i| db.string(i.name).to_owned())
            .collect()
    }
    fn click(&mut self, item: &str) {
        let id = self
            .app()
            .find_item(item)
            .unwrap_or_else(|| panic!("no item {item}"));
        self.app_mut().inject_canvas_event(CanvasEvent::Click(id));
        self.frames(3);
    }
    fn trace_result(&self) -> &TraceResult {
        self.app()
            .trace
            .as_ref()
            .expect("tracing")
            .result
            .as_ref()
            .expect("traced")
    }
    fn press(&mut self, label: &str) {
        self.h.get_by_label(label).click();
        self.frames(3);
    }
}

#[test]
fn adding_an_instance_and_wire_updates_the_view() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    assert_eq!(r.instances(), ["u_mid", "u1"]);
    assert!(!r.has("u2") && !r.info().partial);
    let slang = r.info().slang.expect("slang shown");
    assert!(r.h.query_by_label_contains(&slang.version).is_some());
    w.set_top(THREE);
    r.swapped(0);
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"]);
    assert!(r.has("u2.a") && r.fake.lock().unwrap().boxes.len() == 3);
    let db = r.shown_db();
    assert!(db.nets.iter().any(|n| db.string(n.name) == "w2"));
    let s = r.app().last_swap().expect("old and new kept for the swap");
    assert!(!Arc::ptr_eq(&s.old, &s.new));
    r.h.get_by_label_contains("up to date");
}

#[test]
fn unchanged_content_does_not_build_and_atomic_saves_do() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    let builds = r.info().builds;
    // the same bytes, an editor's swap file and a backup
    w.set_top(TWO);
    w.write(".top.sv.swp", "x");
    w.write("top.sv~", "x");
    r.run_for(900);
    assert_eq!(r.info().builds, builds);
    // a rename-style save, twice (the watched file has a new inode after the first)
    for (n, body) in [THREE, TWO].into_iter().enumerate() {
        let tmp = w.path("top.sv.tmp123");
        std::fs::write(&tmp, top(body)).unwrap();
        std::fs::rename(&tmp, w.path("top.sv")).unwrap();
        r.swapped(n);
    }
    assert_eq!(r.instances(), ["u_mid", "u1"]);
}

#[test]
fn half_typed_edit_keeps_the_view_and_the_fix_recovers() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    let generation = r.info().generation;
    // in the middle of typing a third instance, with the second one gone
    w.set_top("  logic w;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u2 (.a(w), .y(");
    let mut check = |r: &mut Rig| {
        r.assert_filled();
        assert_eq!(r.instances(), ["u_mid", "u1"], "the good view stays");
    };
    r.until_checking("the verdict", &mut check, |r| {
        !r.info().building && (!r.info().held.is_empty() || r.info().failure.is_some())
    });
    r.frames(3);
    check(&mut r);
    assert_eq!((r.info().swaps, r.info().generation), (0, generation));
    assert!(!r.info().diagnostics.is_empty());
    r.h.get_by_label_contains("Problems: ");
    // the problem list opens, and a click on a line goes to the editor
    let conf = w.path("conf").join("editor.toml");
    std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
    std::fs::write(
        &conf,
        "editor = \"custom\"\ncustom = [\"/bin/true\", \"{file}\"]\n",
    )
    .unwrap();
    r.app_mut().set_editor_config(Some(conf));
    r.h.get_by_label_contains("Problems: ").click();
    r.frames(3);
    r.h.get_by_label("Problems");
    let first = r
        .info()
        .diagnostics
        .iter()
        .find(|d| d.file.is_some())
        .expect("a located diagnostic")
        .to_string();
    r.h.get_by_label(&first).click();
    r.until("the editor", |r| {
        r.app()
            .notice
            .as_ref()
            .is_some_and(|n| n.starts_with("opened ") && n.contains("top.sv"))
    });
    // finished
    w.set_top(THREE);
    r.swapped(0);
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"]);
    let i = r.info();
    assert!(
        i.held.is_empty() && i.failure.is_none() && !i.partial,
        "{i:?}"
    );
}

#[test]
fn partial_builds_swap_unless_they_lose_something() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    // an error that loses nothing: shown, with the badge
    w.set_top(&format!("{THREE}\n  logic z;\n  assign z = nope;"));
    r.swapped(0);
    assert!(r.info().partial && r.info().held.is_empty());
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"]);
    r.h.get_by_label_contains("partial: the sources have errors");
    // an error that loses instances: held, until asked for
    w.set_top(&format!("{TWO}\n  logic z;\n  assign z = nope;"));
    r.until("the held build", |r| !r.info().held.is_empty());
    r.frames(3);
    let why = r.info().held.join("; ");
    assert!(why.contains("top loses 1 instance"), "{why}");
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"]);
    r.press("Show anyway");
    r.swapped(1);
    assert_eq!(r.instances(), ["u_mid", "u1"]);
    assert!(r.info().partial && r.info().held.is_empty());
}

#[test]
fn renaming_things_remaps_focus_selection_tree_trace_and_search() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    let mid = r.child(&vec![], "u_mid");
    let u1 = r.child(&vec![], "u1");
    r.app_mut().dispatch(Action::ToggleExpand(mid.clone()));
    r.app_mut().dispatch(Action::Select(Some(u1.clone())));
    r.frames(3);
    r.click("u1.y");
    assert_eq!(r.app().state.selection(), Some(&u1));
    let seed = r.trace_result().seed.clone();
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut().dispatch(Action::SetSearchQuery("u1".into()));
    r.frames(3);
    assert!(!r.app().state.search.results.is_empty());
    // a new instance in front shifts every id
    let shifted = "  logic w, s;\n  leaf u0 (.a(a), .y(s));\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(y));";
    let mut lit = r.fake.lock().unwrap().lit_frames.len();
    w.set_top(shifted);
    r.swapped(0);
    {
        let f = r.fake.lock().unwrap();
        lit = lit.min(f.lit_frames.len());
        assert!(
            f.lit_frames[lit..].iter().all(|n| *n > 0),
            "the trace highlight went dark"
        );
    }
    assert_eq!(r.instances(), ["u0", "u_mid", "u1"]);
    let u1 = r.child(&vec![], "u1");
    assert_eq!(r.app().state.selection(), Some(&u1));
    let mid = r.child(&vec![], "u_mid");
    assert!(
        r.app().state.is_expanded(&mid),
        "expansion followed by name"
    );
    assert_eq!(r.trace_result().seed, seed, "the same signal is traced");
    let hits = &r.app().state.search.results;
    assert!(
        hits.iter().any(|h| h.label.ends_with("u1") && h.path == u1),
        "{hits:?}"
    );
    r.app_mut().dispatch(Action::CloseSearch);

    // focus inside u_mid; then its instance is renamed
    let mid = r.child(&vec![], "u_mid");
    r.app_mut().dispatch(Action::Dive(mid.clone()));
    r.frames(5);
    let l1 = r.child(&mid, "l1");
    r.app_mut().dispatch(Action::Select(Some(l1)));
    r.frames(3);
    assert_eq!(r.instances(), ["l0", "l1"]);
    // the focus survives a change next to it
    w.write("leaf.sv", "module leaf (input logic a, output logic y);\n  logic n;\n  assign n = a;\n  assign y = n;\nendmodule\n");
    r.swapped(1);
    assert_eq!(r.instances(), ["l0", "l1"]);
    assert!(r.app().state.selection().is_some());
    w.set_top(&shifted.replace("u_mid", "u_core"));
    r.swapped(2);
    assert!(
        r.app().state.focus().is_empty(),
        "nearest surviving ancestor"
    );
    assert_eq!(r.app().state.selection(), None);
    assert_eq!(r.instances(), ["u0", "u_core", "u1"]);
    let note = r.app().notice.clone().unwrap_or_default();
    assert!(note.contains("u_mid is gone"), "{note}");
    // the remark does not outlive the next version
    w.set_top(shifted);
    r.swapped(3);
    assert_eq!(r.app().notice, None);
}

#[test]
fn a_vanished_trace_seed_closes_the_trace_with_a_note() {
    if !have_slang() {
        return;
    }
    let w = Work::new(THREE);
    let mut r = live(&w);
    r.click("u2.a");
    assert!(r.app().trace.is_some());
    w.set_top(TWO);
    r.swapped(0);
    assert!(r.app().trace.is_none());
    let note = r.app().notice.clone().unwrap_or_default();
    assert!(note.contains("traced signal is gone"), "{note}");
}

#[test]
fn five_quick_saves_end_in_the_last_state() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    for k in 0..5 {
        w.set_top(&format!(
            "{TWO}\n  logic z{k};\n  leaf x{k} (.a(a), .y(z{k}));"
        ));
        r.run_for(70);
        r.assert_filled();
    }
    r.until("the last save", |r| r.has("x4") && !r.info().building);
    r.run_for(800);
    assert_eq!(r.instances(), ["u_mid", "u1", "x4"]);
    let i = r.info();
    assert!(!i.building && !i.pending && i.failure.is_none(), "{i:?}");
}

#[test]
fn editing_a_package_rebuilds_its_users() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    let width = |r: &Rig| {
        let db = r.shown_db();
        db.nets
            .iter()
            .find(|n| db.string(n.name) == "bus")
            .unwrap()
            .width
    };
    assert_eq!(width(&r), 4);
    w.write("p.sv", &PKG.replace("4", "12"));
    r.swapped(0);
    assert_eq!(width(&r), 12);
}

#[test]
fn a_new_file_is_offered_and_only_added_when_asked() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    w.write(
        "extra.sv",
        "module extra (input logic a);\n  logic q;\n  assign q = a;\nendmodule\n",
    );
    r.until("the notice", |r| !r.info().unlisted.is_empty());
    r.frames(3);
    r.h.get_by_label_contains("extra.sv is not in the filelist");
    // not added by itself: an instance of it stays unresolved
    let uses = "  logic w;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(y));\n  extra u_x (.a(a));";
    w.set_top(uses);
    r.until("the instance", |r| r.has("u_x") && !r.info().building);
    let unresolved = |r: &Rig| {
        let rows = r.app().cached_children(&vec![]).unwrap().as_ref().unwrap();
        !rows.iter().find(|c| c.name == "u_x").unwrap().resolved
    };
    r.frames(3);
    assert!(unresolved(&r));
    let swaps = r.info().swaps;
    r.press("Add for this session");
    r.swapped(swaps);
    assert!(!unresolved(&r), "{:?}", r.info());
    assert!(r.info().unlisted.is_empty());
    // and it is watched from now on
    let swaps = r.info().swaps;
    w.write(
        "extra.sv",
        "module extra (input logic a);\n  logic q2;\n  assign q2 = a;\nendmodule\n",
    );
    r.swapped(swaps);
}

#[test]
fn a_first_build_that_fails_recovers_on_a_good_save() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    w.write("top.sv", "modul top; garbage\n");
    let mut r = rig();
    r.start(w.source());
    r.until("the failure", |r| {
        matches!(r.app().state.build, BuildState::Failed { .. }) && !r.info().building
    });
    r.frames(3);
    r.h.get_by_label("Build failed");
    r.h.get_by_label_contains("Watching the sources");
    r.h.get_by_label_contains("waiting for a fix");
    let BuildState::Failed { diags, .. } = &r.app().state.build else {
        unreachable!()
    };
    assert!(!diags.is_empty());
    // another broken save: the card stays, no spinner replaces it
    let builds = r.info().builds;
    w.write("top.sv", "modul top; more garbage\n");
    r.until_checking(
        "the second failure",
        |r| assert!(matches!(r.app().state.build, BuildState::Failed { .. })),
        |r| r.info().builds > builds,
    );
    w.set_top(TWO);
    r.until("recovery", |r| r.app().is_ready());
    r.frames(3);
    r.assert_filled();
    assert_eq!(r.instances(), ["u_mid", "u1"]);
}

#[test]
fn watching_can_be_switched_off_and_on() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = rig();
    r.app_mut().set_watch(false);
    r.start(w.source());
    r.ready();
    assert!(!r.info().watching);
    r.h.get_by_label_contains("update on save is off");
    w.set_top(THREE);
    r.run_for(900);
    assert_eq!((r.info().builds, r.info().swaps), (1, 0));
    // the View menu switches it on, which catches up
    r.press("View");
    r.press("Update on save");
    r.swapped(0);
    assert!(r.info().watching && r.has("u2"));
    r.app_mut().set_watch(false);
    r.frames(10);
    w.set_top(TWO);
    r.run_for(900);
    assert!(r.has("u2"));
}

#[test]
fn drags_and_dialogs_defer_the_swap_and_layout_undo_survives() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = live(&w);
    r.app_mut().inject_canvas_event(CanvasEvent::Moved {
        def_name: "top".into(),
        key: "i:u1".into(),
        pos: [10.0, 20.0],
    });
    r.frames(3);
    assert!(r.app().can_undo_layout());
    r.fake.lock().unwrap().dragging = true;
    w.set_top(THREE);
    r.until("the prepared version", |r| r.info().pending);
    r.run_for(500);
    assert_eq!(r.info().swaps, 0);
    assert!(!r.has("u2"));
    r.h.get_by_label_contains("waiting for the drag or dialog");
    // moving elsewhere meanwhile: the new version is prepared for where the user is then, and
    // the jump asked for happens
    let mid = r.child(&vec![], "u_mid");
    r.frames(1);
    r.app_mut().dispatch(Action::ToggleExpand(mid.clone()));
    r.frames(3);
    let l1 = r.child(&mid, "l1");
    r.app_mut().dispatch(Action::Reveal(l1));
    r.frames(3);
    r.fake.lock().unwrap().dragging = false;
    r.swapped(0);
    let mid = r.child(&vec![], "u_mid");
    let l1 = r.child(&mid, "l1");
    assert_eq!(r.app().state.focus(), &mid);
    assert_eq!(r.app().state.selection(), Some(&l1));
    assert!(!r.fake.lock().unwrap().flies.is_empty());
    r.app_mut().dispatch(Action::Up);
    r.frames(3);
    assert!(r.has("u2"));
    assert!(r.app().can_undo_layout(), "undo survives the swap");
    assert!(!r.app().arrangement().is_empty());

    // the bundle dialog
    r.click("u1.a");
    let id = r.app().find_item("u1.y").unwrap();
    r.app_mut().inject_canvas_event(CanvasEvent::Toggle(id));
    r.frames(3);
    r.app_mut().open_bundle_dialog();
    r.frames(3);
    assert!(r.app().dialog.is_some());
    let picked = r.app().selected_signals();
    assert_eq!(picked.len(), 2);
    w.set_top(TWO);
    r.until("the prepared version", |r| r.info().pending);
    r.run_for(400);
    assert!(r.has("u2"));
    r.app_mut().dialog = None;
    r.swapped(1);
    assert!(!r.has("u2"));
    assert_eq!(r.app().selected_signals(), picked, "selected signals stay");
}

#[test]
fn the_camera_the_user_moved_stays_put() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let app = App::new(Box::new(RenderCanvas::headless()), Session::default(), None);
    let mut r = rig_of(app, Default::default());
    r.start(w.source());
    r.ready();
    r.app_mut().inject_canvas_command(CanvasCmd::ZoomIn);
    r.app_mut().inject_canvas_command(CanvasCmd::ZoomIn);
    r.h.input_mut()
        .events
        .push(egui::Event::PointerMoved(pos2(5.0, 500.0)));
    r.run_for(1500);
    let before = r.app().view_info().unwrap();
    assert!(!before.following_fit && !before.animating, "{before:?}");
    w.set_top(THREE);
    r.until_checking(
        "the swap",
        |r| assert!(r.app().view_info().is_some() && r.app().current_scene().is_some()),
        |r| r.info().swaps == 1,
    );
    r.run_for(800);
    let after = r.app().view_info().unwrap();
    assert!(
        (after.zoom - before.zoom).abs() < 1e-3,
        "{before:?} {after:?}"
    );
    assert!(!after.following_fit);
}

#[test]
fn saved_convention_files_are_applied() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let conf = w.path("conf");
    std::fs::create_dir_all(&conf).unwrap();
    let user = conf.join("user.toml");
    let mut r = rig();
    r.app_mut().enable_convention_files_with(Some(user.clone()));
    r.app_mut().set_project_override(Some(conf.clone()));
    r.start(w.source());
    r.ready();
    assert_eq!(r.app().scene_bundle_count(), 0);
    let builds = r.info().builds;
    let rule = "schema_version = 1\n\n[[bundle]]\nname = \"AY\"\nmatch = '^(?P<sig>a|y)$'\nmin_members = 2\n";
    std::fs::write(&user, rule).unwrap();
    r.until_checking(
        "the rule",
        |r| r.assert_filled(),
        |r| r.app().scene_bundle_count() > 0,
    );
    // half-typed: the view keeps the rules and says why
    std::fs::write(&user, "schema_version = 1\n[[bundle]]\nname = ").unwrap();
    r.until("the complaint", |r| {
        r.app().notice.as_ref().is_some_and(|n| n.contains("user"))
    });
    r.frames(5);
    assert!(r.app().scene_bundle_count() > 0);
    std::fs::write(&user, "schema_version = 1\n").unwrap();
    r.until("no rules", |r| r.app().scene_bundle_count() == 0);
    assert_eq!(r.info().builds, builds, "conventions need no build");
}

/// slang whose next run hangs after `hang` has been created (that run only).
fn slow_slang(w: &Work) -> PathBuf {
    let real = SlangRunner::locate().unwrap().path;
    let p = w.dir.path().join("slow-slang");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then exec '{0}' --version; fi\nif rm '{1}' 2>/dev/null; then sleep 300; fi\nexec '{0}' \"$@\"\n",
            real.display(),
            w.dir.path().join("hang").display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

#[test]
fn a_running_build_shows_its_time_can_be_cancelled_and_yields_to_newer_saves() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let mut r = rig();
    let slang = slow_slang(&w);
    r.app_mut().set_slang(Some(slang));
    r.start(w.source());
    r.ready();
    let hang = w.dir.path().join("hang");
    // save, and wait until the slang run for it hangs
    let hanging = |r: &mut Rig, body: &str| {
        std::fs::write(&hang, "").unwrap();
        w.set_top(body);
        let gone = hang.clone();
        r.until("the hanging build", move |r| {
            r.info().building && !gone.exists()
        });
    };
    hanging(&mut r, THREE);
    r.run_for(300);
    r.assert_filled();
    r.h.get_by_label_contains("building…");
    r.press("Cancel build");
    r.until("cancelled", |r| !r.info().building);
    r.frames(3);
    r.h.get_by_label("build cancelled");
    assert!(!r.has("u2"));
    r.press("Rebuild");
    r.swapped(0);
    assert!(r.has("u2"));
    // a hanging build of an old save gives way to a newer one (builds here are short)
    hanging(&mut r, TWO);
    w.set_top(&format!("{TWO}\n  logic q;\n  leaf late (.a(a), .y(q));"));
    r.until("the newer save", |r| r.has("late"));
    // closing the app while slang hangs does not wait for it
    hanging(&mut r, THREE);
    let t = Instant::now();
    drop(r);
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_second_viewer_of_the_same_cache_gets_its_own() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let _first = live(&w);
    let mut second = live(&w);
    second.frames(3);
    let note = second.app().notice.clone().unwrap_or_default();
    assert!(note.contains("in use by another viewer"), "{note}");
    assert!(second.has("u1"));
}

#[test]
fn prebuilt_designs_are_not_live() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TWO);
    let out = rtlv_frontend::build_design(
        &rtlv_frontend::SlangConfig {
            files: ["p.sv", "leaf.sv", "mid.sv", "top.sv"]
                .map(|f| w.path(f))
                .to_vec(),
            top: Some("top".into()),
            ..Default::default()
        },
        &w.path("cache"),
    )
    .unwrap();
    let mut r = rig();
    r.start(Source::Design(out.index_path));
    r.until("the view", |r| r.app().is_ready());
    r.frames(3);
    assert!(r.app().live_info().is_none());
    r.h.get_by_label("View").click();
    r.frames(3);
    assert!(r.h.query_by_label("Update on save").is_none());
}

fn design_of(sv: &str, top: &str) -> (tempfile::TempDir, Design) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.sv");
    std::fs::write(&file, sv).unwrap();
    let out = rtlv_frontend::build_design(
        &rtlv_frontend::SlangConfig {
            files: vec![file],
            top: Some(top.into()),
            ..Default::default()
        },
        &dir.path().join("db"),
    )
    .unwrap();
    let d = Design::open(out.index_path).unwrap();
    (dir, d)
}

#[test]
fn losses_cover_every_kind_and_ignore_order() {
    if !have_slang() {
        return;
    }
    let base = |ports: &str, body: &str| {
        format!(
            "module leaf (input logic a, output logic y);\n  assign y = a;\nendmodule\nmodule top (input logic a{ports});\n{body}\nendmodule\n"
        )
    };
    let full = "  logic w, spare;\n  leaf u0 (.a(a), .y(w));\n  leaf u1 (.a(w), .y());";
    let (_a, old) = design_of(&base(", input logic b", full), "top");
    let lost = |ports: &str, body: &str| {
        let (_d, new) = design_of(&base(ports, body), "top");
        rtlv_app::remap::losses(&old, &new).join("; ")
    };
    assert_eq!(lost(", input logic b", full), "");
    // order does not matter, additions do not count
    let reordered = "  logic spare, w, more;\n  leaf u1 (.a(w), .y());\n  leaf u0 (.a(a), .y(w));\n  leaf u2 (.a(a), .y(more));";
    assert_eq!(lost(", input logic b", reordered), "");
    assert_eq!(lost("", full), "top loses 1 port, 1 net");
    assert_eq!(
        lost(", input logic b", &full.replace(", spare", "")),
        "top loses 1 net"
    );
    assert_eq!(
        lost(", input logic b", &full.replace(".a(w)", ".a()")),
        "top loses 1 connection"
    );
    let (_o, other) = design_of("module other; endmodule\n", "other");
    let why = rtlv_app::remap::losses(&old, &other).join("; ");
    assert!(
        why.contains("top top disappears") && why.contains("leaf loses"),
        "{why}"
    );
}

#[test]
fn expansion_follows_the_definition_and_a_partial_first_build_is_shown() {
    if !have_slang() {
        return;
    }
    let body =
        |n: u32| format!("{TWO}\n  pm #(.N({n})) u_p (.a(a));\n  logic z;\n  assign z = nope;");
    let pm = "module pm #(parameter int N = 1) (input logic a);\nendmodule\n";
    let w = Work::new(TWO);
    w.write("leaf.sv", &format!("{LEAF}{pm}"));
    w.set_top(&body(2));
    // broken from the start: what can be recovered is shown, with the badge
    let mut r = live(&w);
    assert!(r.info().partial);
    r.h.get_by_label_contains("partial: the sources have errors");
    r.assert_filled();
    let key = |r: &mut Rig| {
        let p = r.child(&vec![], "u_p");
        r.app_mut().dispatch(Action::Select(Some(p.clone())));
        r.frames(3);
        r.app().info_for(&p).unwrap().module_key_hex.clone()
    };
    let before = key(&mut r);
    r.app_mut()
        .dispatch(Action::ToggleBundle(before.clone(), "x:y".into()));
    r.frames(3);
    w.set_top(&body(3));
    r.swapped(0);
    let after = key(&mut r);
    assert_ne!(before, after);
    let set = &r.app().state.session.bundle_expanded;
    assert!(set.contains(&(after, "x:y".into())), "{set:?}");
    assert!(!set.contains(&(before, "x:y".into())));
}

fn copy_mini_riscv(to: &Path) -> Vec<PathBuf> {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mini_riscv");
    let mut files = Vec::new();
    for e in std::fs::read_dir(from).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "sv") {
            let t = to.join(p.file_name().unwrap());
            std::fs::copy(&p, &t).unwrap();
            files.push(t);
        }
    }
    files.sort_by_key(|p| (!p.ends_with("rv_pkg.sv"), p.clone()));
    files
}

#[test]
fn save_to_view_on_mini_riscv() {
    if !have_slang() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let files = copy_mini_riscv(dir.path());
    let top = dir.path().join("rv_top.sv");
    let original = std::fs::read_to_string(&top).unwrap();
    let mut r = rig();
    r.start(Source::Sv {
        files,
        filelists: Vec::new(),
        incdirs: Vec::new(),
        defines: Vec::new(),
        top: "rv_top".into(),
        cache: dir.path().join("cache"),
    });
    r.ready();
    let mut times = Vec::new();
    for k in 0..5 {
        let at = original.rfind("endmodule").unwrap();
        let mut text = original.clone();
        text.insert_str(
            at,
            &format!("  logic probe_{k};\n  assign probe_{k} = 1'b0;\n"),
        );
        let t = Instant::now();
        std::fs::write(&top, text).unwrap();
        r.until("the swap", |r| r.info().swaps > k);
        times.push(t.elapsed());
    }
    times.sort();
    println!(
        "mini_riscv save-to-view: median {:?}, all {times:?}",
        times[times.len() / 2]
    );
    // the target is 1 s; leave room for a loaded test machine
    assert!(times[times.len() / 2] < Duration::from_secs(5), "{times:?}");
}
