//! T20: following edits, modules the top does not instantiate, and editor notifications. Real
//! slang on scratch copies (skipped without slang) and the app run frame by frame. Sockets are
//! made in scratch directories; no user configuration or running viewer or editor is touched.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::{App, LiveInfo};
use rtlv_app::canvas::{CanvasCmd, CanvasEvent, FakeCanvas, FakeState, RenderCanvas};
use rtlv_app::pipeline::Source;
use rtlv_app::state::{Action, NodePath, Session};
use rtlv_cli::ipc::{self, Notice};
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
/// `mid` with a third instance.
const MID3: &str = "module mid (input logic a, output logic y, output logic [p::W-1:0] bus);\n  logic t, s;\n  leaf l0 (.a(a), .y(t));\n  leaf l1 (.a(t), .y(y));\n  leaf l2 (.a(t), .y(s));\n  assign bus = '0;\nendmodule\n";
const TWO: &str = "  logic w;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(y));";
const THREE: &str = "  logic w, w2;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(w2));\n  leaf u2 (.a(w2), .y(y));";

fn top(body: &str) -> String {
    format!(
        "module top (input logic a, output logic y, output logic [p::W-1:0] bus);\n{body}\nendmodule\n"
    )
}

struct Work {
    dir: tempfile::TempDir,
    files: Vec<&'static str>,
}

impl Work {
    fn new() -> Work {
        let w = Work {
            dir: tempfile::tempdir().unwrap(),
            files: vec!["p.sv", "leaf.sv", "mid.sv", "top.sv"],
        };
        std::fs::create_dir_all(w.path("src")).unwrap();
        w.write("p.sv", PKG);
        w.write("leaf.sv", LEAF);
        w.write("mid.sv", MID);
        w.write("top.sv", &top(TWO));
        w
    }
    /// One more file in the build.
    fn with(mut self, name: &'static str, text: &str) -> Work {
        self.write(name, text);
        self.files.push(name);
        self
    }
    fn path(&self, n: &str) -> PathBuf {
        let root = self.dir.path().canonicalize().unwrap();
        match n {
            "cache" | "src" | "conf" | "run" => root.join(n),
            _ => root.join("src").join(n),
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
            files: self.files.iter().map(|f| self.path(f)).collect(),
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
    fn until(&mut self, what: &str, done: impl Fn(&Rig) -> bool) {
        let t = Instant::now();
        loop {
            self.frame();
            if done(self) {
                return;
            }
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "timed out waiting for {what}: {:?} focus {:?} chip {:?} notice {:?}",
                self.app().live_info(),
                self.app().state.focus(),
                self.app().chip(),
                self.app().notice
            );
        }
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
    fn ready(&mut self) {
        self.until("the view", |r| r.app().is_ready() && !r.info().building);
        self.frames(5);
    }
    /// Save and wait until the new version is on screen.
    fn save(&mut self, w: &Work, name: &str, text: &str) {
        let after = self.info().swaps;
        w.write(name, text);
        self.swapped(after);
    }
    fn swapped(&mut self, after: usize) {
        self.until("a swap", |r| {
            r.info().swaps > after && !r.info().pending && !r.info().building
        });
        self.until("the view", |r| r.app().is_ready());
        self.frames(4);
    }
    fn has(&self, item: &str) -> bool {
        self.app().find_item(item).is_some()
    }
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
    fn dive(&mut self, p: &NodePath) {
        self.app_mut().dispatch(Action::Dive(p.clone()));
        self.frames(4);
    }
    /// Name of the module on screen.
    fn shown(&self) -> String {
        let a = self.app();
        let sc = &a.current_scene().expect("a scene").1;
        sc.def_name().to_owned()
    }
    fn marked(&self, item: &str) -> bool {
        let id = self
            .app()
            .find_item(item)
            .unwrap_or_else(|| panic!("no item {item}"));
        self.app().new_marks().contains(&id)
    }
    fn chip(&self) -> Option<String> {
        self.app().chip().map(|c| c.text)
    }
    fn press(&mut self, label: &str) {
        self.h.get_by_label(label).click();
        self.frames(4);
    }
    fn root(&self) -> String {
        self.app().root_names()[self.app().state.session.root].clone()
    }
    fn orphans(&self) -> Vec<String> {
        let t = self.app().tops().expect("live");
        t.orphans.iter().cloned().collect()
    }
}

#[test]
fn follow_goes_to_the_edited_module_marks_and_frames_what_is_new() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = live(&w);
    assert!(r.app().state.session.follow, "on by default");
    r.save(&w, "mid.sv", MID3);
    let mid = r.child(&vec![], "u_mid");
    assert_eq!(r.app().state.focus(), &mid);
    assert_eq!(r.shown(), "mid");
    assert!(r.marked("l2") && !r.marked("l0"));
    let c = r.app().chip().expect("a chip");
    assert!(
        c.new_items >= 1 && c.text.starts_with('+') && !c.text.contains(" in "),
        "{c:?}"
    );
    {
        let f = r.fake.lock().unwrap();
        assert_eq!(f.new_marks, *r.app().new_marks());
        let t = f.framed.last().expect("framed");
        assert!(t.items.iter().all(|i| f.new_marks.contains(i)));
    }
    r.h.get_by_label(&c.text);
    // "Show" frames again, also after the marker was lost to navigation
    r.dive(&Vec::new());
    assert!(r.app().new_marks().is_empty());
    assert_eq!(r.chip().unwrap(), format!("{} in top.u_mid", c.text));
    let framed = r.fake.lock().unwrap().framed.len();
    r.press("Show");
    assert_eq!(r.app().state.focus(), &mid);
    assert!(r.marked("l2"));
    assert_eq!(r.fake.lock().unwrap().framed.len(), framed + 1);
    r.press("Dismiss new items");
    assert!(r.chip().is_none());
}

#[test]
fn follow_keeps_an_edited_focus_and_picks_the_closest_instance() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = live(&w);
    r.app_mut().set_follow_quiet(Duration::ZERO);
    let mid = r.child(&vec![], "u_mid");
    r.dive(&mid);
    // the focus was edited: stay
    r.save(&w, "mid.sv", MID3);
    assert_eq!(r.app().state.focus(), &mid);
    assert!(r.marked("l2"));
    // a package changes modules all over: stay
    r.save(&w, "p.sv", &PKG.replace("W = 4", "W = 6"));
    assert_eq!(r.app().state.focus(), &mid);
    // leaf is instantiated in top too: the instance below the focus
    r.save(
        &w,
        "leaf.sv",
        &LEAF.replace(
            "assign y = a;",
            "logic q;\n  assign q = a;\n  assign y = q;",
        ),
    );
    assert_eq!(r.shown(), "leaf");
    let l0 = r.child(&mid, "l0");
    assert_eq!(r.app().state.focus(), &l0);
    // and back to the top when that is what was saved
    w.set_top(THREE);
    r.until("top", |r| r.app().is_ready() && r.has("u2"));
    assert_eq!(r.app().state.focus(), &NodePath::new());
    assert!(r.marked("u2"));
}

#[test]
fn the_editors_cursor_line_chooses_among_the_modules_of_a_file() {
    if !have_slang() {
        return;
    }
    let pair = |x: &str, y: &str| {
        format!(
            "module one (input logic a);\n  logic q;\n  assign q = a;{x}\nendmodule\n\
             module two (input logic a);\n  logic q;\n  assign q = a;{y}\nendmodule\n"
        )
    };
    let w = Work::new().with("pair.sv", &pair("", ""));
    w.set_top(&format!(
        "{TWO}\n  one u_one (.a(a));\n  two u_two (.a(a));"
    ));
    let mut r = rig();
    let run = w.path("run");
    std::fs::create_dir_all(&run).unwrap();
    r.app_mut().set_notify_dir(Some(run.join("rtlv")));
    r.start(w.source());
    r.ready();
    r.app_mut().set_follow_quiet(Duration::ZERO);
    // only the second module is edited: the first is not mistaken for it
    r.save(&w, "pair.sv", &pair("", "\n  logic z;"));
    assert_eq!(r.shown(), "two");
    r.dive(&Vec::new());
    // both edited, the cursor in the second one: the notice comes over the socket
    let send = |line, show| {
        let n = Notice {
            file: w.path("pair.sv"),
            line: Some(line),
            nvim_server: None,
            show,
        };
        assert!(ipc::send(&run.join("rtlv"), &n), "delivered");
    };
    let builds = r.info().builds;
    send(7, false);
    r.run_for(700);
    assert_eq!(r.info().builds, builds, "a notice builds nothing");
    assert_eq!(r.shown(), "top", "and by itself moves nothing");
    r.save(&w, "pair.sv", &pair("\n  logic m;", "\n  logic m;"));
    assert_eq!(r.shown(), "two");
    r.dive(&Vec::new());
    r.save(&w, "pair.sv", &pair("\n  logic n;", "\n  logic n;"));
    assert_eq!(r.shown(), "one", "the hint was for one version only");
    // "show this module" is obeyed at once, whether or not edits are followed
    r.app_mut().dispatch(Action::ToggleFollow);
    send(7, true);
    r.until("two", |r| r.app().is_ready() && r.shown() == "two");
    // a module the build does not have yet is said so, and shown once it exists
    w.write("other.sv", "module other (input logic a);\nendmodule\n");
    r.until("the offer", |r| !r.info().unlisted.is_empty());
    let n = Notice {
        file: w.path("other.sv"),
        show: true,
        ..Notice::default()
    };
    assert!(ipc::send(&run.join("rtlv"), &n));
    r.until("the explanation", |r| {
        r.app()
            .notice
            .as_ref()
            .is_some_and(|n| n.contains("other.sv"))
    });
    r.app_mut().add_file_for_session(w.path("other.sv"));
    r.until("other", |r| r.app().is_ready() && r.shown() == "other");
    let socket = r.app().notify_socket().expect("listening");
    assert!(socket.exists());
    drop(r);
    assert!(!socket.exists(), "removed with the viewer");
    assert_eq!(std::fs::read_dir(run.join("rtlv")).unwrap().count(), 0);
}

#[test]
fn input_a_trace_or_follow_off_keep_the_view_and_offer_the_edit() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = live(&w);
    // the user has just done something
    r.app_mut().inject_canvas_command(CanvasCmd::ZoomIn);
    r.save(&w, "mid.sv", MID3);
    assert_eq!(r.shown(), "top");
    assert!(r.fake.lock().unwrap().framed.is_empty());
    let offer = r.chip().expect("offered");
    assert!(
        offer.contains("in top.u_mid") && offer.starts_with('+'),
        "{offer}"
    );
    r.press("Show");
    assert_eq!(r.shown(), "mid");
    assert!(r.marked("l2"));
    assert_eq!(r.fake.lock().unwrap().framed.len(), 1);

    // follow switched off in the View menu: remembered, and nothing moves
    r.app_mut().set_follow_quiet(Duration::ZERO);
    r.dive(&Vec::new());
    r.press("View");
    r.press("Follow edits");
    assert!(!r.app().state.session.follow);
    let kept = Session::from_json(&r.app().state.session.to_json()).unwrap();
    assert!(!kept.follow);
    assert!(Session::from_json("{}").unwrap().follow);
    r.save(&w, "mid.sv", MID);
    r.save(&w, "mid.sv", MID3);
    assert_eq!(r.shown(), "top");
    assert!(r.chip().unwrap().contains("in top.u_mid"));
    // an addition to the view itself is marked, but the camera stays
    let framed = r.fake.lock().unwrap().framed.len();
    r.save(&w, "top.sv", &top(THREE));
    assert!(r.marked("u2"));
    assert_eq!(r.fake.lock().unwrap().framed.len(), framed);
    assert!(r.chip().unwrap().starts_with('+'));
    r.app_mut().dispatch(Action::ToggleFollow);

    // with a trace open
    let id = r.app().find_item("u1.y").unwrap();
    r.app_mut().inject_canvas_event(CanvasEvent::Click(id));
    r.frames(4);
    assert!(r.app().trace.is_some() && !r.app().may_move());
    r.save(&w, "mid.sv", MID);
    r.save(&w, "mid.sv", MID3);
    assert_eq!(r.shown(), "top");
    r.app_mut().close_trace();
    assert!(r.app().may_move());
    // a real click counts as input
    r.app_mut().set_follow_quiet(Duration::from_millis(300));
    r.run_for(400);
    assert!(r.app().may_move());
    r.h.input_mut()
        .events
        .push(egui::Event::PointerMoved(pos2(700.0, 500.0)));
    r.frame();
    assert!(r.app().may_move(), "the pointer passing over is none");
    r.h.get_by_label("View").click();
    r.frame();
    assert!(!r.app().may_move());
}

#[test]
fn additions_are_framed_readably_and_framing_never_enters_a_box() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut app = App::new(Box::new(RenderCanvas::headless()), Session::default(), None);
    // 60 `mid` would form one instance group (ADR-0015): the module is to be large as drawn
    let ws = w.dir.path().join("ws.toml");
    std::fs::write(
        &ws,
        "schema_version = 1\n[instance_groups]\nmin_members = 0\n",
    )
    .unwrap();
    app.set_convention_files(None, Some(ws));
    let mut r = rig_of(app, Default::default());
    r.start(w.source());
    r.ready();
    // many instances: the module is far too large to read as a whole
    let many: String = (0..60)
        .map(|i| format!("  logic m{i};\n  mid g{i} (.a(a), .y(m{i}), .bus());\n"))
        .collect();
    r.save(&w, "top.sv", &top(&format!("{TWO}\n{many}")));
    r.run_for(1200);
    r.app_mut().set_follow_quiet(Duration::ZERO);
    r.app_mut().inject_canvas_command(CanvasCmd::Fit);
    r.run_for(1200);
    let fitted = r.app().view_info().unwrap();
    assert!(fitted.zoom < 0.5, "{fitted:?}");
    // one more box, which has instances and so could be entered
    let more = format!("{TWO}\n{many}  logic n;\n  mid added (.a(a), .y(n), .bus());");
    r.save(&w, "top.sv", &top(&more));
    r.run_for(1500);
    let v = r.app().view_info().unwrap();
    assert!(v.zoom >= 0.65, "readable: {v:?}");
    assert!(!v.animating && !v.enter_hint, "{v:?}");
    assert_eq!(r.app().state.focus(), &NodePath::new(), "never entered");
    assert!(r.marked("added"));
    let seen = r.app().item_screen_rect("added").expect("on screen");
    let canvas = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(1500.0, 1000.0));
    assert!(
        canvas.contains_rect(seen) && seen.height() > 40.0,
        "{seen:?}"
    );
}

#[test]
fn a_new_module_is_viewable_as_it_is_written() {
    if !have_slang() {
        return;
    }
    let w = Work::new().with("stage.sv", "// to be written\n");
    let mut r = live(&w);
    r.app_mut().set_follow_quiet(Duration::ZERO);
    assert!(r.orphans().is_empty());
    assert!(r.h.query_by_label("NOT INSTANTIATED").is_none());
    let stage = |body: &str| {
        format!("module stage (input logic d, input logic e, output logic q);\n{body}\nendmodule\n")
    };
    // ports
    r.save(&w, "stage.sv", &stage(""));
    assert_eq!((r.root(), r.shown()), ("stage".into(), "stage".into()));
    assert_eq!(r.orphans(), ["stage"]);
    r.h.get_by_label("NOT INSTANTIATED");
    r.h.get_by_label("top top");
    assert!(r.has("d") && r.chip().is_none(), "{:?}", r.chip());
    // an instance
    r.save(&w, "stage.sv", &stage("  leaf u0 ();"));
    assert_eq!(r.shown(), "stage");
    assert!(r.marked("u0"));
    assert!(r.chip().unwrap().starts_with("+1 item"));
    // wires
    r.save(
        &w,
        "stage.sv",
        &stage("  logic t;\n  leaf u0 (.a(d), .y(t));\n  assign q = t & e;"),
    );
    assert!(r.chip().is_some() && !r.app().new_marks().is_empty());
    // back to the configured top, and to the new module again, through the tree
    r.press("top top");
    assert_eq!(r.shown(), "top");
    r.h.get_by_label("top stage").click();
    r.frames(4);
    assert_eq!(r.shown(), "stage");
    // instantiated: the view goes where it was wired in, and the section is empty again
    let used = format!("{TWO}\n  logic k;\n  stage u_s (.d(a), .e(w), .q(k));");
    r.save(&w, "top.sv", &top(&used));
    assert_eq!((r.root(), r.shown()), ("top".into(), "top".into()));
    assert!(r.marked("u_s"));
    r.frames(4);
    // saving the module once more drops the extra top it no longer needs
    r.save(&w, "stage.sv", &stage("  assign q = d & e;"));
    assert!(r.orphans().is_empty(), "{:?}", r.orphans());
    assert_eq!(r.app().root_names(), ["top"]);
    assert_eq!(r.shown(), "stage");
    // removing the instance makes it a top again
    r.save(&w, "top.sv", &top(TWO));
    assert_eq!(r.orphans(), ["stage"], "{:?}", r.info());
    assert!(r.info().held.is_empty());
}

#[test]
fn watching_an_orphan_when_it_gets_instantiated_moves_to_the_instance() {
    if !have_slang() {
        return;
    }
    let w = Work::new().with("stage.sv", "// to be written\n");
    let mut r = live(&w);
    r.app_mut().set_follow_quiet(Duration::ZERO);
    r.save(&w, "stage.sv", "module stage (input logic d);\nendmodule\n");
    assert_eq!(r.root(), "stage");
    // follow off: the user stays on the module, now found below the top
    r.app_mut().dispatch(Action::ToggleFollow);
    r.save(&w, "top.sv", &top(&format!("{TWO}\n  stage u_s (.d(a));")));
    assert_eq!(r.shown(), "stage");
    r.save(
        &w,
        "stage.sv",
        "module stage (input logic d);\n  logic z;\nendmodule\n",
    );
    assert_eq!(r.app().root_names(), ["top"]);
    let u = r.child(&vec![], "u_s");
    assert_eq!((r.shown(), r.app().state.focus()), ("stage".into(), &u));
}

#[test]
fn a_module_that_cannot_be_a_top_is_listed_with_the_reason() {
    if !have_slang() {
        return;
    }
    let w = Work::new().with("need.sv", "// to be written\n");
    let mut r = live(&w);
    r.save(
        &w,
        "need.sv",
        "module need #(parameter int N) (input logic [N-1:0] d);\nendmodule\n",
    );
    let dropped = r.app().tops().unwrap().dropped.clone();
    assert_eq!(dropped.len(), 1, "{dropped:?} {:?}", r.info());
    assert_eq!(dropped[0].0, "need");
    assert!(dropped[0].1.contains("need"), "{dropped:?}");
    r.h.get_by_label("NOT INSTANTIATED");
    r.h.get_by_label_contains("need: cannot be viewed by itself");
    assert_eq!(r.shown(), "top");
    // an unrelated save does not ask slang for it again, and the reason stays
    r.save(&w, "mid.sv", MID3);
    assert_eq!(r.app().tops().unwrap().dropped, dropped);
    assert!(
        !r.info()
            .diagnostics
            .iter()
            .any(|d| d.msg.contains("additional top")),
        "{:?}",
        r.info().diagnostics
    );
    // fixed
    r.save(
        &w,
        "need.sv",
        "module need #(parameter int N = 2) (input logic [N-1:0] d);\nendmodule\n",
    );
    assert_eq!(r.orphans(), ["need"]);
    assert!(r.app().tops().unwrap().dropped.is_empty());
}

#[test]
fn files_added_to_the_filelist_or_the_session_become_viewable() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let list = w.path("files.f");
    let names = |extra: &[&str]| -> String {
        w.files
            .iter()
            .chain(extra)
            .map(|f| format!("{}\n", w.path(f).display()))
            .collect()
    };
    std::fs::write(&list, names(&[])).unwrap();
    let mut r = rig();
    r.start(Source::Sv {
        files: Vec::new(),
        filelists: vec![list.clone()],
        incdirs: Vec::new(),
        defines: Vec::new(),
        top: "top".into(),
        cache: w.path("cache"),
    });
    r.ready();
    r.app_mut().set_follow_quiet(Duration::ZERO);
    w.write("listed.sv", "module listed (input logic a);\nendmodule\n");
    r.run_for(600);
    r.save(&w, "files.f", &names(&["listed.sv"]));
    r.until("the module", |r| r.orphans() == ["listed"]);
    // a file only added for the session
    w.write("extra.sv", "module extra (input logic a);\nendmodule\n");
    r.until("the offer", |r| {
        r.info().unlisted.iter().any(|f| f.ends_with("extra.sv"))
    });
    r.app_mut().set_follow_quiet(rtlv_app::app::FOLLOW_QUIET);
    let after = r.info().swaps;
    r.press("Add for this session");
    r.swapped(after);
    assert!(
        r.orphans().contains(&"extra".to_owned()),
        "{:?}",
        r.orphans()
    );
    // the click was input: offered, not forced
    assert_eq!(
        r.chip().as_deref(),
        Some("new module extra"),
        "{:?}",
        r.info()
    );
    r.press("Show");
    assert_eq!(r.shown(), "extra");
}

/// A headless Neovim with no configuration, listening in a scratch directory.
struct Nvim(std::process::Child);

impl Drop for Nvim {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_received_neovim_address_is_where_open_in_editor_goes() {
    if Command::new("nvim").arg("--version").output().is_err() {
        eprintln!("SKIP: nvim not available");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // a socket path has to fit in an address (about 100 bytes), whatever TMPDIR is
    let short = tempfile::Builder::new()
        .prefix("rtlv-nv-")
        .tempdir_in(if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        })
        .unwrap();
    let sock = short.path().join("n.sock");
    let scratch = |c: &mut Command| {
        for v in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            c.env(v, dir.path());
        }
        c.env("XDG_RUNTIME_DIR", short.path());
    };
    let mut c = Command::new("nvim");
    c.args(["--headless", "-u", "NONE", "-i", "NONE", "--listen"])
        .arg(&sock)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    scratch(&mut c);
    let _nvim = Nvim(c.spawn().unwrap());
    let t = Instant::now();
    while !sock.exists() {
        assert!(t.elapsed() < Duration::from_secs(20), "no nvim socket");
        std::thread::sleep(Duration::from_millis(20));
    }
    // shell syntax in a file name stays a file name
    let file = dir.path().join("it's $(touch pwned) a.sv");
    std::fs::write(&file, "1\n2\n3\n4\n").unwrap();
    let conf = dir.path().join("editor.toml");
    std::fs::write(&conf, "editor = \"neovim\"\n").unwrap();

    let mut r = rig();
    r.app_mut().set_editor_config(Some(conf));
    // a live session whose build fails is enough to take notices
    r.start(Source::Sv {
        files: vec![dir.path().join("missing.sv")],
        filelists: Vec::new(),
        incdirs: Vec::new(),
        defines: Vec::new(),
        top: "top".into(),
        cache: dir.path().join("cache"),
    });
    let notice = |server: &str| Notice {
        file: file.clone(),
        line: Some(1),
        nvim_server: Some(server.to_owned()),
        show: false,
    };
    r.app_mut().editor_notice(notice("-c qa!"));
    assert_eq!(r.app().editor_server(), None, "malformed: refused");
    r.app_mut().editor_notice(notice(sock.to_str().unwrap()));
    assert_eq!(r.app().editor_server(), sock.to_str());
    r.app_mut().open_in_editor(file.to_str().unwrap(), 3, 1);
    r.until("nvim", |r| {
        r.app()
            .notice
            .as_ref()
            .is_some_and(|n| n.starts_with("opened "))
    });
    let mut q = Command::new("nvim");
    q.arg("--server")
        .arg(&sock)
        .args(["--remote-expr", "expand('%:p') . '|' . line('.')"]);
    scratch(&mut q);
    let out = q.output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("it's $(touch pwned) a.sv|3"), "{said}");
    assert!(!dir.path().join("pwned").exists());
}
