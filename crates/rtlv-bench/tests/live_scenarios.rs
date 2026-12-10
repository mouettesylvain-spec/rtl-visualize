//! T28: adversarial live-editing scenarios, end to end through the app (real slang, real watcher
//! and build threads, frame by frame, on scratch copies; the canvas is the app's fake one).
//!
//! Run once with the helper (default discovery, after `scripts/build_helper.sh`) and once with
//! `RTLV_SLANG_HELPER=off`. Every test prints which slang it used and the verdict of each save
//! (`--nocapture`). `RTLV_T28_MNT=<writable dir under /mnt>` enables the polled-path scenario;
//! it works in a new sub-directory there and removes it.
//!
//! Tests marked `ignore = "T28 ..."` reproduce open defects (docs/handoffs/T28.md); run them
//! with `--ignored`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::vec2;
use egui_kittest::Harness;
use rtlv_app::app::{App, LiveInfo};
use rtlv_app::canvas::{FakeCanvas, FakeState};
use rtlv_app::pipeline::Source;
use rtlv_app::state::{Action, BuildState, NodePath, Session};
use rtlv_db::{ChildRef, Design};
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

const HDR: &str = "`define T28_ZERO 4'h0\n";
const PKG: &str = "package p;\n  localparam int W = 4;\nendpackage\n";
const LEAF: &str = "module leaf (input logic a, output logic y);\n  assign y = a;\nendmodule\n";
const MID: &str = "`include \"defs.svh\"\nmodule mid (input logic a, output logic y, output logic [p::W-1:0] bus);\n  logic t;\n  leaf l0 (.a(a), .y(t));\n  leaf l1 (.a(t), .y(y));\n  assign bus = `T28_ZERO;\nendmodule\n";
const HEAD: &str = "module top (input logic a, output logic y, output logic [p::W-1:0] bus);\n";
const TWO: &str = "  logic w;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(y));";
const THREE: &str = "  logic w, w2;\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(w2));\n  leaf u2 (.a(w2), .y(y));";
const FILES: [&str; 4] = ["p.sv", "leaf.sv", "mid.sv", "top.sv"];

fn top(body: &str) -> String {
    format!("{HEAD}{body}\nendmodule\n")
}

struct Work {
    dir: tempfile::TempDir,
}

impl Work {
    fn new() -> Work {
        Work::at(tempfile::tempdir().unwrap())
    }
    fn at(dir: tempfile::TempDir) -> Work {
        let w = Work { dir };
        std::fs::create_dir_all(w.path("src")).unwrap();
        w.write("defs.svh", HDR);
        w.write("p.sv", PKG);
        w.write("leaf.sv", LEAF);
        w.write("mid.sv", MID);
        w.write("top.sv", &top(TWO));
        w
    }
    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }
    fn path(&self, n: &str) -> PathBuf {
        match n {
            "cache" | "src" => self.root().join(n),
            _ => self.root().join("src").join(n),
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
            files: FILES.map(|f| self.path(f)).to_vec(),
            filelists: Vec::new(),
            incdirs: vec![self.path("src")],
            defines: Vec::new(),
            top: "top".into(),
            cache: self.path("cache"),
        }
    }
}

/// How a save ended.
#[derive(Debug)]
#[allow(dead_code)]
enum Verdict {
    Swapped {
        partial: bool,
    },
    Held(Vec<String>),
    Failed(String),
    /// A build ran but nothing changed on screen and nothing was reported.
    Quiet,
    /// No build ran at all.
    NoBuild,
}

struct Rig {
    h: Harness<'static, App>,
    fake: Arc<Mutex<FakeState>>,
    /// Frames on which the view was blank or not ready.
    blank: Vec<String>,
    frames: u64,
}

impl Rig {
    fn new() -> Rig {
        let canvas = FakeCanvas::default();
        let fake = canvas.0.clone();
        let app = App::new(Box::new(canvas), Session::default(), None);
        let h = Harness::builder()
            .with_size(vec2(1500.0, 1000.0))
            .build_state(|ctx, app: &mut App| app.ui(ctx), app);
        Rig {
            h,
            fake,
            blank: Vec::new(),
            frames: 0,
        }
    }
    fn live(w: &Work) -> Rig {
        Rig::live_with(w, w.source(), None)
    }
    fn live_with(_w: &Work, source: Source, slang: Option<PathBuf>) -> Rig {
        let mut r = Rig::new();
        // "Follow edits" is on by default and would move the view to the edited module; the
        // scenarios that want that switch it back on.
        r.app_mut().state.session.follow = false;
        if slang.is_some() {
            r.app_mut().set_slang(slang);
        }
        r.start(source);
        r.until("the first view", |r| {
            r.app().is_ready() && !r.info().building
        });
        r.settle();
        r.report_slang();
        r
    }
    fn report_slang(&self) {
        let s = self.info().slang.expect("slang");
        eprintln!("slang: {} notice {:?}", s.path.display(), s.notice);
        let off = std::env::var("RTLV_SLANG_HELPER").is_ok_and(|v| v == "off");
        if off {
            assert!(!s.path.ends_with("rtlv-slang"), "helper used although off");
        }
        if std::env::var_os("RTLV_REQUIRE_HELPER").is_some() && !off {
            assert!(s.notice.is_none(), "{s:?}");
        }
    }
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
    /// One frame; once something has been shown, every later frame must show something.
    fn frame(&mut self, watch: bool) {
        let shows = self.fake.lock().unwrap().shows;
        self.h.step();
        self.frames += 1;
        if watch {
            let a = self.app();
            let mut why = Vec::new();
            if !matches!(a.state.build, BuildState::Ready(_)) {
                why.push(format!("state {:?}", a.state.build));
            }
            if a.current_scene().is_none() {
                why.push("no scene".into());
            }
            if self.fake.lock().unwrap().shows <= shows {
                why.push("canvas not shown".into());
            }
            if !why.is_empty() {
                let n = self.frames;
                self.blank.push(format!("frame {n}: {}", why.join(", ")));
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    fn until(&mut self, what: &str, done: impl Fn(&Rig) -> bool) {
        let t = Instant::now();
        let watch = self.frames > 0 && self.app().is_ready();
        loop {
            self.frame(watch);
            if done(self) {
                return;
            }
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "timed out waiting for {what}: {:?} {:?} notice {:?} instances {:?}",
                self.app().state.build,
                self.app().live_info(),
                self.app().notice,
                self.app().design().map(|_| self.instances()),
            );
        }
    }
    fn settle(&mut self) {
        for _ in 0..5 {
            self.frame(false);
            self.app_mut().settle(Duration::from_secs(10));
        }
    }
    fn run_for(&mut self, ms: u64) {
        let watch = self.app().is_ready();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(ms) {
            self.frame(watch);
        }
    }
    /// Wait until no build runs or is pending and none starts for `quiet` ms.
    fn quiesce(&mut self, quiet: u64) {
        let mut since = Instant::now();
        let mut seen = (usize::MAX, usize::MAX);
        let t = Instant::now();
        while since.elapsed() < Duration::from_millis(quiet) {
            self.run_for(20);
            let i = self.info();
            if i.building || i.pending || (i.builds, i.swaps) != seen {
                since = Instant::now();
                seen = (i.builds, i.swaps);
            }
            assert!(t.elapsed() < Duration::from_secs(60), "never quiet: {i:?}");
        }
        self.settle();
    }
    /// Do `edit` and report how it ended.
    fn save(&mut self, what: &str, edit: impl FnOnce()) -> Verdict {
        let before = self.info();
        edit();
        let t = Instant::now();
        while self.info().builds == before.builds && t.elapsed() < Duration::from_secs(4) {
            self.run_for(20);
        }
        self.quiesce(900);
        let i = self.info();
        let v = if i.swaps > before.swaps {
            Verdict::Swapped { partial: i.partial }
        } else if i.builds == before.builds {
            Verdict::NoBuild
        } else if !i.held.is_empty() {
            Verdict::Held(i.held.clone())
        } else if let Some(f) = &i.failure {
            Verdict::Failed(f.clone())
        } else {
            Verdict::Quiet
        };
        let first = i.diagnostics.first().map(ToString::to_string);
        eprintln!(
            "save [{what}]: {v:?}; shows {:?}; {} diagnostics, first {first:?}",
            self.instances(),
            i.diagnostics.len()
        );
        v
    }
    fn instances_at(&self, root: usize) -> Vec<String> {
        let d: &Arc<Design> = self.app().design().expect("a design");
        let key = d.roots()[root].1;
        let db = d.module(&key).unwrap();
        db.instances
            .iter()
            .map(|i| db.string(i.name).to_owned())
            .collect()
    }
    /// Instances of the module on screen.
    fn instances(&self) -> Vec<String> {
        let a = self.app();
        let d: &Arc<Design> = a.design().expect("a design");
        let sc = &a.current_scene().expect("a scene").1;
        let key = d.module_chain(&sc.hier).unwrap().pop().unwrap().unwrap();
        let db = d.module(&key).unwrap();
        db.instances
            .iter()
            .map(|i| db.string(i.name).to_owned())
            .collect()
    }
    fn shown(&self) -> String {
        self.app().current_scene().unwrap().1.def_name().to_owned()
    }
    fn nets(&self) -> Vec<(String, u32)> {
        let a = self.app();
        let d: &Arc<Design> = a.design().unwrap();
        let sc = &a.current_scene().unwrap().1;
        let key = d.module_chain(&sc.hier).unwrap().pop().unwrap().unwrap();
        let db = d.module(&key).unwrap();
        db.nets
            .iter()
            .map(|n| (db.string(n.name).to_owned(), n.width))
            .collect()
    }
    fn has_net(&self, n: &str) -> bool {
        self.nets().iter().any(|(m, _)| m == n)
    }
    fn width(&self, n: &str) -> u32 {
        self.nets().iter().find(|(m, _)| m == n).unwrap().1
    }
    fn child(&self, at: &NodePath, name: &str) -> NodePath {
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
    fn orphans(&self) -> Vec<String> {
        self.app().tops().unwrap().orphans.iter().cloned().collect()
    }
    fn set_top_and_wait(&mut self, w: &Work, body: &str) {
        w.set_top(body);
        self.until("the new top", |r| r.instances().contains(&"u2".to_owned()));
        self.quiesce(1200);
    }
    fn assert_never_blank(&self) {
        assert!(
            self.blank.is_empty(),
            "{} blank frames of {}: {:?}",
            self.blank.len(),
            self.frames,
            &self.blank[..self.blank.len().min(5)]
        );
    }
    fn assert_clean(&self) {
        let i = self.info();
        assert!(
            !i.partial && i.held.is_empty() && i.failure.is_none() && !i.building && !i.pending,
            "{i:?}"
        );
    }
}

/// `v` must leave a usable view that still has `u_mid` and `u1`, and say that something is wrong.
fn kept_and_reported(r: &Rig, what: &str, v: &Verdict) {
    let got = r.instances_at(0);
    assert!(
        got.contains(&"u_mid".to_owned()) && got.contains(&"u1".to_owned()),
        "[{what}] lost instances without being asked: {got:?} ({v:?})"
    );
    let i = r.info();
    assert!(
        !i.diagnostics.is_empty() || i.failure.is_some(),
        "[{what}] broken sources, nothing reported: {v:?} {i:?}"
    );
    match v {
        Verdict::Swapped { partial } => assert!(partial, "[{what}] swapped as if clean"),
        Verdict::Held(_) | Verdict::Failed(_) => {}
        v => panic!("[{what}] {v:?} {i:?}"),
    }
}

/// Save every broken text in turn over `file`, then the good one.
fn broken_then_fixed(file: &str, broken: &[(&str, String)], good: &str) {
    let w = Work::new();
    let mut r = Rig::live(&w);
    let original = std::fs::read_to_string(w.path(file)).unwrap();
    for (what, text) in broken {
        let v = r.save(what, || w.write(file, text));
        kept_and_reported(&r, what, &v);
        let v = r.save("back to the original", || w.write(file, &original));
        assert!(!matches!(v, Verdict::NoBuild), "[{what}] fix ignored");
        r.assert_clean();
        assert_eq!(r.instances(), ["u_mid", "u1"], "[{what}]");
    }
    let v = r.save("a real edit afterwards", || w.write(file, good));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_clean();
    r.assert_never_blank();
}

#[test]
fn add_a_module_an_instance_and_a_wire() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let stage = "module stage (input logic d, output logic q);\n  assign q = ~d;\nendmodule\n";
    let v = r.save("new module in a listed file", || {
        w.write("leaf.sv", &format!("{LEAF}{stage}"));
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    assert_eq!(r.orphans(), ["stage"]);
    let body = format!("{TWO}\n  stage u_s ();");
    let v = r.save("instance without connections", || w.set_top(&body));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    assert_eq!(r.instances(), ["u_mid", "u1", "u_s"]);
    let body = format!("{TWO}\n  logic k;\n  stage u_s (.d(w), .q(k));");
    let v = r.save("wire", || w.set_top(&body));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    assert!(r.has_net("k"));
    r.assert_clean();
    r.assert_never_blank();
}

#[test]
fn a_new_file_is_added_and_instantiated() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let new = w.path("fresh.sv");
    std::fs::write(&new, "").unwrap();
    r.until("the offer", |r| !r.info().unlisted.is_empty());
    r.quiesce(600);
    let swaps = r.info().swaps;
    r.app_mut().add_file_for_session(new.clone());
    r.quiesce(900);
    eprintln!("added an empty file: {:?}", r.info());
    r.save("module typed into it", || {
        std::fs::write(&new, "module fresh (input logic d);\nendmodule\n").unwrap();
    });
    assert_eq!(r.orphans(), ["fresh"]);
    r.save("instantiated", || {
        w.set_top(&format!("{TWO}\n  fresh u_f (.d(a));"));
    });
    assert_eq!(r.instances(), ["u_mid", "u1", "u_f"]);
    assert!(r.info().swaps > swaps);
    r.assert_clean();
    r.assert_never_blank();
}

#[test]
fn half_typed_assign() {
    if !have_slang() {
        return;
    }
    let broken: Vec<(&str, String)> = [
        "  assign",
        "  assign y",
        "  logic z;\n  assign z =",
        "  logic z;\n  assign z = a &",
        "  logic z;\n  assign z = (a",
        "  logic z;\n  assign z = a ?",
        "  logic z;\n  assign {z,",
        "  logic z;\n  assign z = w[",
    ]
    .iter()
    .map(|s| (*s, top(&format!("{TWO}\n{s}"))))
    .collect();
    broken_then_fixed("top.sv", &broken, &top(THREE));
}

#[test]
fn half_typed_always_block() {
    if !have_slang() {
        return;
    }
    let broken: Vec<(&str, String)> = [
        "  always",
        "  always_ff @(",
        "  always_ff @(posedge a) begin",
        "  logic z;\n  always_comb begin\n    if (a) begin",
        "  logic z;\n  always_comb case (a)",
        "  logic z;\n  always_ff @(posedge a) z <=",
        "  initial begin",
        "  function automatic logic f(",
        "  generate\n  for (genvar i = 0; i <",
    ]
    .iter()
    .map(|s| (*s, top(&format!("{TWO}\n{s}"))))
    .collect();
    broken_then_fixed("top.sv", &broken, &top(THREE));
}

/// An instance typed in FRONT of the existing ones swallows text up to the next `;`.
#[test]
fn half_typed_instance_above_the_others() {
    if !have_slang() {
        return;
    }
    let broken: Vec<(&str, String)> = ["  leaf", "  leaf u9", "  leaf u9 (", "  leaf u9 (.a("]
        .iter()
        .map(|s| (*s, top(&format!("  logic w;\n{s}\n  mid u_mid (.a(a), .y(w), .bus(bus));\n  leaf u1 (.a(w), .y(y));"))))
        .collect();
    broken_then_fixed("top.sv", &broken, &top(THREE));
}

#[test]
fn half_typed_port_header() {
    if !have_slang() {
        return;
    }
    let good = top(TWO);
    let h = HEAD.trim_end();
    let open = h.strip_suffix(");").unwrap();
    let broken: Vec<(&str, String)> = [
        ("trailing comma", format!("{open},")),
        ("port keyword only", format!("{open}, input")),
        ("open range", format!("{open}, input logic [")),
        ("no semicolon", format!("{open})")),
        ("no close paren", open.to_owned()),
        (
            "parameter list",
            "module top #(parameter int N =".to_owned(),
        ),
        ("name only", "module top".to_owned()),
    ]
    .into_iter()
    .map(|(w, head)| (w, good.replacen(h, &head, 1)))
    .collect();
    broken_then_fixed("top.sv", &broken, &top(THREE));
}

#[test]
fn missing_endmodule_in_top() {
    if !have_slang() {
        return;
    }
    broken_then_fixed(
        "top.sv",
        &[("top without endmodule", format!("{HEAD}{TWO}\n"))],
        &top(THREE),
    );
}

#[test]
fn missing_endmodule_and_unterminated_comment_in_a_child_file() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    for (what, file, text) in [
        (
            "leaf without endmodule",
            "leaf.sv",
            LEAF.replace("endmodule\n", ""),
        ),
        (
            "mid without endmodule",
            "mid.sv",
            MID.replace("endmodule\n", ""),
        ),
        ("comment opened in leaf", "leaf.sv", format!("/* {LEAF}")),
        (
            "comment opened in mid body",
            "mid.sv",
            MID.replace("  leaf l1", "  /* leaf l1"),
        ),
        ("comment opened in package", "p.sv", format!("/*\n{PKG}")),
        (
            "string opened in leaf",
            "leaf.sv",
            LEAF.replace("= a;", "= \"a;"),
        ),
        (
            "ifdef never closed",
            "leaf.sv",
            format!("`ifdef NOPE\n{LEAF}"),
        ),
    ] {
        let original = std::fs::read_to_string(w.path(file)).unwrap();
        let v = r.save(what, || w.write(file, &text));
        kept_and_reported(&r, what, &v);
        // what is on screen must still have the contents of the children
        let d = r.app().design().unwrap().clone();
        let mid_key = {
            let top = d.module(&d.roots()[0].1).unwrap();
            top.instances
                .iter()
                .find(|i| top.string(i.name) == "u_mid")
                .and_then(|i| match i.child {
                    ChildRef::Resolved { key, .. } => Some(key),
                    ChildRef::Unresolved { .. } => None,
                })
        };
        let mid = d.module(&mid_key.expect("u_mid still resolved")).unwrap();
        assert_eq!(mid.instances.len(), 2, "[{what}] u_mid lost its instances");
        r.save("fixed", || w.write(file, &original));
        r.assert_clean();
        assert_eq!(r.instances(), ["u_mid", "u1"], "[{what}]");
    }
    r.assert_never_blank();
}

#[test]
fn unterminated_comment_in_top() {
    if !have_slang() {
        return;
    }
    broken_then_fixed(
        "top.sv",
        &[
            (
                "comment before u1",
                top(&TWO.replace("  leaf u1", "  /* leaf u1")),
            ),
            (
                "comment at the top of the file",
                format!("/*\n{}", top(TWO)),
            ),
        ],
        &top(THREE),
    );
}

#[test]
fn package_and_header_only_edits() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    r.app_mut().set_follow_quiet(Duration::ZERO);
    r.app_mut().state.session.follow = true;
    let mid = r.child(&vec![], "u_mid");
    r.app_mut().dispatch(Action::Dive(mid.clone()));
    r.settle();
    r.app_mut().set_follow_quiet(Duration::ZERO);
    assert_eq!(r.shown(), "mid");
    let v = r.save("wider package", || w.write("p.sv", &PKG.replace('4', "9")));
    assert!(matches!(v, Verdict::Swapped { .. }), "{v:?}");
    assert_eq!((r.shown().as_str(), r.width("bus")), ("mid", 9));
    let v = r.save("package syntax error", || {
        w.write("p.sv", "package p;\n  localparam int W = ;\nendpackage\n");
    });
    assert!(!matches!(v, Verdict::NoBuild | Verdict::Quiet), "{v:?}");
    assert_eq!(r.shown(), "mid");
    assert!(!r.info().diagnostics.is_empty());
    let v = r.save("package fixed", || w.write("p.sv", &PKG.replace('4', "7")));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    assert_eq!((r.shown().as_str(), r.width("bus")), ("mid", 7));
    let v = r.save("comment in package", || {
        w.write("p.sv", &format!("// note\n{}", PKG.replace('4', "7")));
    });
    eprintln!("comment-only package edit: {v:?}");
    assert_eq!(r.shown(), "mid");
    let v = r.save("header only: macro changes", || {
        w.write("defs.svh", "`define T28_ZERO t\n");
    });
    assert!(matches!(v, Verdict::Swapped { .. }), "{v:?}");
    assert_eq!(r.shown(), "mid");
    let v = r.save("header broken", || w.write("defs.svh", "`define\n"));
    assert!(!matches!(v, Verdict::NoBuild | Verdict::Quiet), "{v:?}");
    r.save("header fixed", || w.write("defs.svh", HDR));
    r.assert_clean();
    assert_eq!(r.shown(), "mid");
    r.assert_never_blank();
}

#[test]
fn renaming_the_focused_instance_and_its_module() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let dive = |r: &mut Rig| {
        let mid = r.child(&vec![], "u_mid");
        r.app_mut().dispatch(Action::Dive(mid));
        r.settle();
    };
    dive(&mut r);
    // the module of the focused instance is renamed, file and use, one save each
    let v = r.save("definition renamed, use not yet", || {
        w.write("mid.sv", &MID.replace("module mid", "module mid2"));
    });
    eprintln!(
        "-> {v:?}, shown {}, notice {:?}, orphans {:?}",
        r.shown(),
        r.app().notice,
        r.orphans()
    );
    assert_eq!(
        r.shown(),
        "top",
        "u_mid cannot be entered while its module is missing"
    );
    let v = r.save("use renamed", || {
        w.set_top(&TWO.replace("mid u_mid", "mid2 u_mid"))
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_clean();
    dive(&mut r);
    assert_eq!(r.shown(), "mid2");
    // both in one go (a rename refactoring writes both files): the focus stays
    let v = r.save("renamed back in both files at once", || {
        w.write("mid.sv", MID);
        w.set_top(TWO);
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    assert_eq!(
        r.shown(),
        "mid",
        "same instance name: the focus stays on it"
    );
    let v = r.save("focused instance renamed", || {
        w.set_top(&TWO.replace("mid u_mid", "mid u_core"));
    });
    assert!(matches!(v, Verdict::Swapped { .. }), "{v:?}");
    assert_eq!(r.shown(), "top");
    assert!(
        r.app()
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("u_mid")),
        "{:?}",
        r.app().notice
    );
    r.assert_never_blank();
}

fn burst(gap: u64) {
    let w = Work::new();
    let mut r = Rig::live(&w);
    let t = Instant::now();
    for k in 0..5 {
        w.set_top(&format!(
            "{TWO}\n  logic z{k};\n  leaf x{k} (.a(a), .y(z{k}));"
        ));
        if k < 4 {
            r.run_for(gap);
        }
    }
    eprintln!("5 saves in {:?}", t.elapsed());
    r.until("the last save", |r| {
        r.instances().contains(&"x4".to_owned())
    });
    r.quiesce(1200);
    assert_eq!(r.instances(), ["u_mid", "u1", "x4"]);
    eprintln!("builds {} swaps {}", r.info().builds, r.info().swaps);
    r.assert_clean();
    r.assert_never_blank();
}

#[test]
fn five_saves_inside_the_debounce() {
    if have_slang() {
        burst(120);
    }
}

#[test]
fn five_saves_just_beyond_the_debounce() {
    if have_slang() {
        burst(230);
    }
}

/// A wrapper that waits before running the slang the session would use.
fn slow_slang(w: &Work, seconds: &str) -> PathBuf {
    let off = std::env::var("RTLV_SLANG_HELPER").is_ok_and(|v| v == "off");
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rtlv-slang/rtlv-slang");
    let real = if !off && helper.is_file() {
        helper
    } else {
        SlangRunner::locate().unwrap().path
    };
    let p = w.root().join("slow-slang");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then exec '{0}' --version; fi\nsleep {seconds}\nexec '{0}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn saves_during_a_build_end_in_the_last_content() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let slang = slow_slang(&w, "1.2");
    let mut r = Rig::live_with(&w, w.source(), Some(slang));
    // a newer save while building
    w.set_top(THREE);
    r.until("building", |r| r.info().building);
    r.run_for(500);
    w.set_top(&format!("{TWO}\n  logic z;\n  leaf late (.a(a), .y(z));"));
    r.quiesce(1500);
    assert_eq!(r.instances(), ["u_mid", "u1", "late"]);
    r.assert_clean();
    // reverted while the build of the intermediate text runs: the screen must end on the file
    w.set_top(TWO);
    r.quiesce(1500);
    w.set_top(THREE);
    r.until("building", |r| r.info().building);
    r.run_for(300);
    w.set_top(TWO);
    r.quiesce(2500);
    assert_eq!(r.instances(), ["u_mid", "u1"], "{:?}", r.info());
    r.assert_clean();
    r.assert_never_blank();
}

#[test]
fn a_save_during_the_first_build_is_not_lost() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let slang = slow_slang(&w, "1.5");
    let mut r = Rig::new();
    r.app_mut().set_slang(Some(slang));
    r.start(w.source());
    r.until("the first build", |r| {
        r.app().live_info().is_some_and(|i| i.building)
    });
    r.run_for(2000 - 1200);
    w.set_top(THREE);
    r.until("the view", |r| r.app().is_ready());
    r.quiesce(2500);
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"], "{:?}", r.info());
    r.assert_clean();
}

#[test]
fn atomic_and_backup_style_saves() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let target = w.path("top.sv");
    for (round, body) in [THREE, TWO, THREE].iter().enumerate() {
        // vim "backupcopy=no": move away, write anew, delete the backup
        let v = r.save("vim style", || {
            let backup = w.path("top.sv~");
            std::fs::rename(&target, &backup).unwrap();
            std::fs::write(&target, top(body)).unwrap();
            std::fs::remove_file(backup).unwrap();
        });
        assert!(
            matches!(v, Verdict::Swapped { partial: false }),
            "{round} {v:?}"
        );
        r.assert_clean();
    }
    let v = r.save("temp file renamed over, from outside the directory", || {
        let tmp = w.root().join("elsewhere.tmp");
        std::fs::write(&tmp, top(TWO)).unwrap();
        std::fs::rename(tmp, &target).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    let v = r.save("again after the rename", || w.set_top(THREE));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    let v = r.save("truncate, pause, write", || {
        std::fs::write(&target, "").unwrap();
        std::thread::sleep(Duration::from_millis(500));
        std::fs::write(&target, top(TWO)).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    assert_eq!(r.instances(), ["u_mid", "u1"]);
    let v = r.save("file left empty", || std::fs::write(&target, "").unwrap());
    assert!(matches!(v, Verdict::Held(_) | Verdict::Failed(_)), "{v:?}");
    assert_eq!(r.instances_at(0), ["u_mid", "u1"]);
    r.save("restored", || w.set_top(TWO));
    r.assert_clean();
    r.assert_never_blank();
}

#[test]
fn delete_and_restore_files() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    for file in ["leaf.sv", "mid.sv", "p.sv", "top.sv", "defs.svh"] {
        let original = std::fs::read_to_string(w.path(file)).unwrap();
        let v = r.save(&format!("delete {file}"), || {
            std::fs::remove_file(w.path(file)).unwrap();
        });
        assert!(
            matches!(
                v,
                Verdict::Held(_) | Verdict::Failed(_) | Verdict::Swapped { partial: true }
            ),
            "delete {file}: {v:?}"
        );
        assert_eq!(r.instances_at(0), ["u_mid", "u1"], "delete {file}");
        let v = r.save(&format!("restore {file}"), || w.write(file, &original));
        assert!(!matches!(v, Verdict::NoBuild), "restore {file} ignored");
        r.assert_clean();
        assert_eq!(r.instances(), ["u_mid", "u1"], "restore {file}");
        // and later edits of the restored file are still seen
        let v = r.save(&format!("edit restored {file}"), || {
            w.write(
                file,
                &format!(
                    "{original}\n// {file}\nmodule t28_{} ; endmodule\n",
                    file.replace('.', "_")
                ),
            );
        });
        assert!(
            !matches!(v, Verdict::NoBuild),
            "edit of restored {file} ignored"
        );
        r.save("undo", || w.write(file, &original));
        r.assert_clean();
    }
    r.save("delete and restore at once", || {
        std::fs::remove_file(w.path("top.sv")).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        w.set_top(THREE);
    });
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"]);
    r.assert_clean();
    r.assert_never_blank();
}

/// A branch switch may remove the whole source directory and create it again.
#[test]
fn the_source_directory_is_removed_and_recreated() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    r.save("directory removed", || {
        std::fs::remove_dir_all(w.path("src")).unwrap();
    });
    assert_eq!(r.instances_at(0), ["u_mid", "u1"]);
    std::thread::sleep(Duration::from_millis(1500));
    let v = r.save("directory back, with an edit", || {
        std::fs::create_dir_all(w.path("src")).unwrap();
        w.write("defs.svh", HDR);
        w.write("p.sv", PKG);
        w.write("leaf.sv", LEAF);
        w.write("mid.sv", MID);
        w.set_top(THREE);
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    let v = r.save("a later edit", || w.set_top(TWO));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_clean();
    r.assert_never_blank();
}

/// `git stash` / checkout style: the directory is renamed away and another one renamed in.
#[test]
fn the_source_directory_is_swapped_for_another() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let v = r.save("directory replaced", || {
        let next = w.root().join("next");
        std::fs::create_dir_all(&next).unwrap();
        for (n, t) in [
            ("defs.svh", HDR),
            ("p.sv", PKG),
            ("leaf.sv", LEAF),
            ("mid.sv", MID),
        ] {
            std::fs::write(next.join(n), t).unwrap();
        }
        std::fs::write(next.join("top.sv"), top(THREE)).unwrap();
        std::fs::rename(w.path("src"), w.root().join("old")).unwrap();
        std::fs::rename(next, w.path("src")).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    let v = r.save("a later edit", || w.set_top(TWO));
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_clean();
    r.assert_never_blank();
}

/// A source reached through a symlink, edited at its real location.
#[test]
fn a_symlinked_source_is_followed() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let real = w.root().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::rename(w.path("top.sv"), real.join("top.sv")).unwrap();
    std::os::unix::fs::symlink(real.join("top.sv"), w.path("top.sv")).unwrap();
    let mut r = Rig::live(&w);
    let v = r.save("edit of the target", || {
        std::fs::write(real.join("top.sv"), top(THREE)).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_never_blank();
}

#[test]
fn saves_on_a_windows_drive_are_seen() {
    let Some(base) = std::env::var_os("RTLV_T28_MNT") else {
        eprintln!("SKIP: RTLV_T28_MNT not set");
        return;
    };
    if !have_slang() {
        return;
    }
    let dir = tempfile::Builder::new()
        .prefix("rtlv-t28-")
        .tempdir_in(base)
        .unwrap();
    assert!(dir.path().starts_with("/mnt"));
    let w = Work::at(dir);
    let mut r = Rig::live(&w);
    let mut times = Vec::new();
    for body in [THREE, TWO, THREE] {
        let swaps = r.info().swaps;
        let t = Instant::now();
        w.set_top(body);
        r.until("the swap", |r| r.info().swaps > swaps);
        times.push(t.elapsed());
        r.quiesce(1200);
        r.assert_clean();
    }
    eprintln!("/mnt save-to-view: {times:?}");
    let v = r.save("same size, rewritten", || {
        w.set_top(&THREE.replace("u2", "u9"))
    });
    assert!(matches!(v, Verdict::Swapped { .. }), "{v:?}");
    let v = r.save("atomic rename on /mnt", || {
        let tmp = w.path("top.sv.tmp");
        std::fs::write(&tmp, top(TWO)).unwrap();
        std::fs::rename(tmp, w.path("top.sv")).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_never_blank();
}

/// Typing a new module at the end of a listed file, while looking at it.
#[test]
fn a_half_typed_new_module_and_an_edit_of_the_viewed_orphan() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    r.app_mut().state.session.follow = true;
    r.app_mut().set_follow_quiet(Duration::ZERO);
    for partial in [
        "module",
        "module stage",
        "module stage (",
        "module stage (input logic d",
        "module stage (input logic d, output logic q);",
        "module stage (input logic d, output logic q);\n  assign q =",
    ] {
        let v = r.save(partial, || {
            w.write("leaf.sv", &format!("{LEAF}{partial}\n"))
        });
        let top = r.instances_at(0);
        assert_eq!(top, ["u_mid", "u1"], "[{partial}] {v:?}");
        eprintln!("-> shown {} orphans {:?}", r.shown(), r.orphans());
    }
    let stage =
        "module stage (input logic d, output logic q);\n  leaf s0 (.a(d), .y(q));\nendmodule\n";
    r.save("complete", || w.write("leaf.sv", &format!("{LEAF}{stage}")));
    assert_eq!(
        (r.shown().as_str(), r.orphans()),
        ("stage", vec!["stage".to_owned()])
    );
    r.assert_clean();
    // half-typed inside the orphan on screen
    let broken = stage.replace("endmodule", "  assign\nendmodule");
    let v = r.save("broken orphan", || {
        w.write("leaf.sv", &format!("{LEAF}{broken}"))
    });
    assert_eq!(r.shown(), "stage", "{v:?}");
    assert_eq!(r.instances(), ["s0"]);
    let v = r.save("orphan renamed", || {
        w.write(
            "leaf.sv",
            &format!("{LEAF}{}", stage.replace("stage", "stage2")),
        );
    });
    eprintln!(
        "renamed orphan: {v:?}, shown {}, orphans {:?}",
        r.shown(),
        r.orphans()
    );
    assert_eq!(r.orphans(), ["stage2"]);
    let v = r.save("orphan removed", || w.write("leaf.sv", LEAF));
    eprintln!(
        "removed orphan: {v:?}, shown {}, orphans {:?}",
        r.shown(),
        r.orphans()
    );
    assert!(r.orphans().is_empty(), "{:?} {v:?}", r.orphans());
    r.assert_clean();
    r.assert_never_blank();
}

/// Copy-paste mistakes: a duplicate definition, recursion, junk bytes, CRLF.
#[test]
fn duplicates_recursion_and_odd_bytes() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let v = r.save("duplicate definition", || {
        w.write("leaf.sv", &format!("{LEAF}{LEAF}"));
    });
    assert_eq!(r.instances_at(0), ["u_mid", "u1"], "{v:?}");
    r.save("fixed", || w.write("leaf.sv", LEAF));
    r.assert_clean();
    // One instance per level only: with two or more slang's work grows exponentially, see
    // `branching_recursion_does_not_exhaust_memory`.
    let v = r.save("recursion", || {
        w.write(
            "leaf.sv",
            &LEAF.replace("  assign y = a;", "  leaf u_r (.a(a), .y(y));"),
        );
    });
    assert_eq!(r.instances_at(0), ["u_mid", "u1"], "{v:?}");
    assert!(!r.info().diagnostics.is_empty());
    r.save("fixed", || w.write("leaf.sv", LEAF));
    r.assert_clean();
    let v = r.save("latin-1 byte in a comment", || {
        let mut b = b"// d\xe9bit\n".to_vec();
        b.extend_from_slice(top(THREE).as_bytes());
        std::fs::write(w.path("top.sv"), b).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { .. }), "{v:?}");
    r.save("fixed", || w.set_top(TWO));
    r.assert_clean();
    let v = r.save("byte order mark and CRLF", || {
        w.write(
            "top.sv",
            &format!("\u{feff}{}", top(THREE).replace('\n', "\r\n")),
        );
    });
    assert!(matches!(v, Verdict::Swapped { partial: false }), "{v:?}");
    r.assert_never_blank();
}

/// Non-UTF-8 text that ends up in slang's JSON (a string literal).
#[test]
fn a_latin1_byte_in_a_string_literal() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let mut r = Rig::live(&w);
    let v = r.save("latin-1 in $display", || {
        let mut b = format!("{HEAD}{THREE}\n  initial $display(\"d").into_bytes();
        b.extend_from_slice(b"\xe9bit\");\nendmodule\n");
        std::fs::write(w.path("top.sv"), b).unwrap();
    });
    assert!(matches!(v, Verdict::Swapped { .. }), "{v:?} {:?}", r.info());
    assert_eq!(r.instances(), ["u_mid", "u1", "u2"]);
}

/// Highest `VmHWM` (kB) of the processes whose PIDs are appended to a file, sampled every 5 ms
/// until `stop`. A process is sampled while it lives, so the peak it reached is seen up to the
/// last sample (a few MB at most for a runaway slang).
struct PeakMonitor {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<(u64, usize)>,
}

impl PeakMonitor {
    fn start(pids: PathBuf) -> Self {
        use std::sync::atomic::Ordering;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut peak = 0u64;
            let mut seen = std::collections::HashSet::new();
            loop {
                let done = flag.load(Ordering::Relaxed);
                for pid in std::fs::read_to_string(&pids).unwrap_or_default().lines() {
                    let pid = pid.trim();
                    if pid.is_empty() {
                        continue;
                    }
                    seen.insert(pid.to_string());
                    let status = std::fs::read_to_string(format!("/proc/{pid}/status"));
                    let hwm = status.ok().and_then(|s| {
                        s.lines()
                            .find_map(|l| l.strip_prefix("VmHWM:"))
                            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
                    });
                    peak = peak.max(hwm.unwrap_or(0));
                }
                if done {
                    return (peak, seen.len());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        PeakMonitor { stop, thread }
    }
    /// (peak kB, number of slang runs recorded)
    fn stop(self) -> (u64, usize) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

/// Instantiating a parent inside a child that the parent instantiates twice: a plausible
/// copy-paste slip. slang diagnoses it but keeps elaborating exponentially (7 GB after 20 s).
/// The slang run here is capped at 3 GB of address space so the test cannot take the machine
/// down; the assertion is that the viewer limits it by itself.
/// Peak memory: the wrapper records its PID and then `exec`s slang, so the PID is slang's; a
/// thread samples `VmHWM` (peak RSS) from `/proc/<pid>/status` (no `/usr/bin/time`, which
/// minimal systems lack; `getrusage(RUSAGE_CHILDREN)` would mix in the runaway slang of
/// parallel tests).
#[test]
fn branching_recursion_does_not_exhaust_memory() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let real = SlangRunner::locate().unwrap().path;
    let capped = w.root().join("capped-slang");
    let pids = w.root().join("pids");
    std::fs::write(
        &capped,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then exec '{0}' --version; fi\nulimit -v 3000000\necho $$ >> '{1}'\nexec '{0}' \"$@\"\n",
            real.display(),
            pids.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&capped, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut r = Rig::live_with(&w, w.source(), Some(capped));
    std::fs::remove_file(&pids).ok();
    let monitor = PeakMonitor::start(pids);
    let v = r.save("leaf instantiates mid, which has two leaves", || {
        w.write(
            "leaf.sv",
            &LEAF.replace("  assign y = a;", "  mid u_r (.a(a), .y(y), .bus());"),
        );
    });
    let (kb, runs) = monitor.stop();
    eprintln!("{v:?}, slang peak {} MB over {runs} run(s)", kb / 1024);
    assert!(runs > 0, "no slang run was recorded");
    assert_eq!(r.instances_at(0), ["u_mid", "u1"]);
    assert!(
        kb < 500_000,
        "slang grew to {} MB on a 20 line design",
        kb / 1024
    );
}

/// The same slip corrected by the next save: the runaway build must give way.
#[test]
fn a_fix_supersedes_a_runaway_recursive_build() {
    if !have_slang() {
        return;
    }
    let w = Work::new();
    let real = SlangRunner::locate().unwrap().path;
    let capped = w.root().join("capped-slang");
    std::fs::write(
        &capped,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then exec '{0}' --version; fi\nulimit -v 2000000\nexec '{0}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&capped, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut r = Rig::live_with(&w, w.source(), Some(capped));
    w.write(
        "leaf.sv",
        &LEAF.replace("  assign y = a;", "  mid u_r (.a(a), .y(y), .bus());"),
    );
    r.until("building", |r| r.info().building);
    r.run_for(600);
    let t = Instant::now();
    w.write("leaf.sv", LEAF);
    r.set_top_and_wait(&w, THREE);
    eprintln!("recovered {:?} after the fix", t.elapsed());
    r.assert_clean();
    r.assert_never_blank();
}
