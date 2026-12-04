//! T25: the code panel, trace driver rows, the Issues list and markers, and layout stability.
//! Real slang on scratch copies (skipped without slang) and the app run frame by frame; the
//! editor is a script writing its arguments to a scratch file. No user configuration is touched.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Event, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::{App, entry_label, issue_label, show_label};
use rtlv_app::canvas::{CanvasEvent, FakeCanvas, FakeState, RenderCanvas};
use rtlv_app::code::{CodeData, CodeEntry, FileState, Section};
use rtlv_app::pipeline::{RowRole, Source};
use rtlv_app::state::{Action, Session};
use rtlv_frontend::SlangRunner;
use rtlv_render::Id;
use rtlv_scene::{IdTarget, Issue, IssueKind, Severity};

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

/// Line numbers matter to the tests below.
const TOP: &str = "`define DRIVE(dst, src) assign dst = src;
module leaf (input logic clk, input logic [3:0] d, input logic cin,
             output logic [3:0] q, output logic co);
  always_ff @(posedge clk) q <= d;
  assign co = cin;
endmodule
module top (input logic clk, input logic [7:0] a, output logic [3:0] y, output logic z,
            output logic [31:0] w, output logic r);
  logic [3:0] sum;
  logic m, n, t;
  logic dead;
  assign sum = a[3:0] + a[7:4];
  `DRIVE(m, a[0])
  leaf u_leaf (.clk(clk), .d(sum), .cin(), .q(y), .co(n));
  assign z = n ^ m;
  assign w = $bits(sum);
  always_comb begin
    t = a[1];
    r = t;
  end
endmodule
";

/// Eight unused nets (merged into one stub), an open input in a child and one in the top.
const MANY: &str = "module sink (input logic i, input logic spare, output logic o);
  assign o = i;
endmodule
module box_ (input logic i, output logic o);
  sink u_sink (.i(i), .spare(), .o(o));
endmodule
module many (input logic a, output logic y);
  logic n0, n1, n2, n3, n4, n5, n6, n7;
  box_ u_box (.i(a), .o(y));
endmodule
";

/// A bus wide enough to be drawn as one bundle.
const BUS: &str = "module mst (output logic psel, output logic penable, output logic pwrite,
            output logic [7:0] paddr, output logic [7:0] pwdata);
  assign psel = 1'b1;
  assign penable = 1'b0;
  assign pwrite = 1'b1;
  assign paddr = 8'h12;
  assign pwdata = 8'h34;
endmodule
module slv (input logic psel, input logic penable, input logic pwrite,
            input logic [7:0] paddr, input logic [7:0] pwdata, output logic seen);
  assign seen = psel & penable & pwrite & ^paddr & ^pwdata;
endmodule
module bus (output logic seen);
  logic psel, penable, pwrite;
  logic [7:0] paddr, pwdata;
  mst u_m (.psel, .penable, .pwrite, .paddr, .pwdata);
  slv u_s (.psel, .penable, .pwrite, .paddr, .pwdata, .seen);
endmodule
";

struct Work {
    dir: tempfile::TempDir,
    top: &'static str,
}

impl Work {
    fn new(sv: &str, top: &'static str) -> Work {
        let w = Work {
            dir: tempfile::tempdir().unwrap(),
            top,
        };
        w.write(sv);
        w
    }
    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }
    fn file(&self) -> PathBuf {
        self.root().join("t.sv")
    }
    fn write(&self, sv: &str) {
        std::fs::write(self.file(), sv).unwrap();
    }
    fn source(&self, files: Vec<PathBuf>) -> Source {
        Source::Sv {
            files,
            filelists: Vec::new(),
            incdirs: Vec::new(),
            defines: Vec::new(),
            top: self.top.into(),
            cache: self.root().join("cache"),
        }
    }
}

struct Rig {
    h: Harness<'static, App>,
    fake: Arc<Mutex<FakeState>>,
}

fn rig_of(app: App, fake: Arc<Mutex<FakeState>>) -> Rig {
    let h = Harness::builder()
        .with_size(vec2(1500.0, 1100.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    Rig { h, fake }
}

fn rig_with(session: Session, path: Option<PathBuf>) -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    rig_of(App::new(Box::new(canvas), session, path), fake)
}

/// A rig that has built `w` and shows it.
fn live(w: &Work) -> Rig {
    let mut r = rig_with(Session::default(), None);
    r.start(w.source(vec![w.file()]));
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
    fn start(&mut self, s: Source) {
        let ctx = self.h.ctx.clone();
        self.app_mut().start(&ctx, s);
    }
    fn frame(&mut self) {
        self.h.step();
        std::thread::sleep(Duration::from_millis(2));
    }
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
            self.app_mut().settle(Duration::from_secs(10));
        }
    }
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let t = Instant::now();
        loop {
            self.frame();
            if done(self.app()) {
                return;
            }
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "timed out waiting for {what}: {:?} notice {:?}",
                self.app().live_info(),
                self.app().notice
            );
        }
    }
    fn ready(&mut self) {
        self.until("the view", |a| {
            a.is_ready() && a.live_info().is_none_or(|l| !l.building)
        });
        self.frames(5);
    }
    /// Save and wait until the new version is on screen.
    fn save(&mut self, w: &Work, sv: &str) {
        let after = self.app().live_info().unwrap().swaps;
        w.write(sv);
        self.until("a swap", |a| {
            let l = a.live_info().unwrap();
            l.swaps > after && !l.pending && !l.building
        });
        self.ready();
    }
    fn event(&mut self, e: CanvasEvent) {
        self.fake.lock().unwrap().queued.push(e);
        self.frames(4);
    }
    fn item(&self, name: &str) -> Id {
        self.app()
            .find_item(name)
            .unwrap_or_else(|| panic!("no item {name}"))
    }
    fn click(&mut self, name: &str) {
        let id = self.item(name);
        self.event(CanvasEvent::Click(id));
    }
    /// The first item of the view matching `f`.
    fn find(&self, f: impl Fn(&IdTarget, Id) -> bool) -> Option<Id> {
        let (_, sc) = self.app().current_scene().unwrap();
        (1..sc.ids.len() as u32)
            .map(Id)
            .find(|i| sc.ids.get(*i).is_some_and(|t| f(t, *i)))
    }
    fn code(&self) -> CodeData {
        self.app().code().expect("code").clone()
    }
    fn highlight_len(&self) -> usize {
        self.fake.lock().unwrap().highlight.len()
    }
}

fn entries<'a>(c: &'a CodeData, group: &str, s: Section) -> Vec<&'a CodeEntry> {
    c.groups
        .iter()
        .filter(|g| g.path == group)
        .flat_map(|g| &g.sections)
        .filter(|x| x.0 == s)
        .flat_map(|x| &x.1)
        .collect()
}

/// `(line, marked text)` of each entry.
fn marks(v: &[&CodeEntry]) -> Vec<(u32, String)> {
    v.iter()
        .map(|e| (e.line, e.snippet.marked().to_owned()))
        .collect()
}

fn index_of(c: &CodeData, want: &CodeEntry) -> usize {
    c.entries().position(|e| e == want).unwrap()
}

fn fake_editor(dir: &Path) -> (PathBuf, PathBuf) {
    let (script, out) = (dir.join("ed.sh"), dir.join("args.txt"));
    std::fs::write(
        &script,
        format!(
            "printf '%s\\n' \"$@\" > '{0}.tmp' && mv '{0}.tmp' '{0}'\n",
            out.display()
        ),
    )
    .unwrap();
    let config = dir.join("config/rtlv/editor.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        format!(
            "editor = \"custom\"\ncustom = [\"/bin/sh\", \"{}\", \"{{file}}\", \"{{line}}\", \"{{col}}\"]\n",
            script.display()
        ),
    )
    .unwrap();
    (config, out)
}

#[test]
fn a_clicked_pin_shows_its_code_across_the_hierarchy_and_opens_and_navigates() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TOP, "top");
    let mut r = live(&w);
    let (config, out) = fake_editor(&w.root());
    r.app_mut().set_editor_config(Some(config));
    r.click("u_leaf.d");
    let c = r.code();
    let paths: Vec<&str> = c.groups.iter().map(|g| g.path.as_str()).collect();
    assert_eq!(paths, ["top", "top.u_leaf"], "parents first");
    assert_eq!(
        marks(&entries(&c, "top", Section::Declaration)),
        [(9, "sum".into())]
    );
    assert_eq!(
        marks(&entries(&c, "top", Section::Drivers)),
        [(12, "sum".into())]
    );
    let pins = entries(&c, "top", Section::Pins);
    assert_eq!(marks(&pins), [(14, "sum".into())]);
    assert_eq!(pins[0].what, "into .d of u_leaf");
    let read = entries(&c, "top.u_leaf", Section::Readers);
    assert_eq!(marks(&read), [(4, "d".into())]);
    assert_eq!(read[0].snippet.text, "always_ff @(posedge clk) q <= d;");
    // a use that is not understood is listed as such
    let other = entries(&c, "top", Section::Other);
    assert_eq!(marks(&other), [(16, "sum".into())], "{c:#?}");
    assert!(other[0].what.starts_with("other use"), "{}", other[0].what);
    assert!(c.entries().all(|e| e.snippet.state == FileState::Current));
    assert!(r.h.query_all_by_label("Declaration (1)").next().is_some());
    assert!(r.h.query_all_by_label("Other uses (1)").next().is_some());

    // clicking the line opens the editor at line and column
    let drv = entries(&c, "top", Section::Drivers)[0].clone();
    r.h.get_by_label(&entry_label(Section::Drivers, &drv))
        .click();
    r.frames(3);
    r.until("the editor", |a| {
        a.notice.as_ref().is_some_and(|n| n.starts_with("opened "))
    });
    let args = std::fs::read_to_string(&out).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args[0].ends_with("t.sv"), "{args:?}");
    assert_eq!(&args[1..], ["12", "10"]);

    // the other button goes to the canvas: into the child, the panel stays
    let button = show_label("top.u_leaf", read[0]);
    r.h.get_by_label(&button).click();
    r.frames(6);
    assert_eq!(r.app().state.focus(), &vec![0]);
    assert!(r.app().trace.is_some(), "the panel stays open");
    assert_eq!(r.code(), c);
    assert!(r.highlight_len() > 0, "the trace highlight follows");
    let framed = r.fake.lock().unwrap().framed.clone();
    let sel = r.fake.lock().unwrap().selection;
    assert_eq!(framed.last().map(|t| t.items[0]), sel);
    // back up, to the pin
    let i = index_of(&c, entries(&c, "top", Section::Pins)[0]);
    r.app_mut().activate_code_entry(i);
    r.frames(6);
    assert!(r.app().state.focus().is_empty());
    assert_eq!(r.app().state.selection(), Some(&vec![0]));
    assert_eq!(r.fake.lock().unwrap().selection, Some(r.item("u_leaf.d")));
}

#[test]
fn macros_bits_ports_nets_and_search_hits_all_have_code() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TOP, "top");
    let mut r = live(&w);
    // a boundary port: the bit ranges of partial uses are given
    r.click("a");
    let c = r.code();
    let reads = entries(&c, "top", Section::Readers);
    let bits: Vec<_> = reads.iter().filter_map(|e| e.bits.clone()).collect();
    assert!(bits.contains(&"[3:0]".to_owned()), "{bits:?}");
    assert!(bits.contains(&"[7:4]".to_owned()), "{bits:?}");
    // inside a macro: the whole invocation is marked
    r.click("z");
    let seed = r.app().trace.as_ref().unwrap().result.clone().unwrap();
    assert_eq!(seed.signals.len(), 1);
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut().dispatch(Action::SetSearchQuery("m".to_owned()));
    r.frames(4);
    let at = r
        .app()
        .state
        .search
        .results
        .iter()
        .position(|h| h.kind == "net" && h.label == "top.m")
        .expect("net hit");
    r.app_mut().dispatch(Action::SearchMove(at as i32));
    r.app_mut().dispatch(Action::SearchAccept);
    r.frames(6);
    let c = r.code();
    let drv = entries(&c, "top", Section::Drivers);
    assert_eq!(marks(&drv), [(13, "`DRIVE(m, a[0])".into())], "{c:#?}");
    // a plain wire
    let wire = r.app().net_item("sum").expect("wire sum");
    r.event(CanvasEvent::Click(wire));
    assert_eq!(
        marks(&entries(&r.code(), "top", Section::Drivers)),
        [(12, "sum".into())]
    );
    // an unused net, drawn as a stub of its own
    let dead = r
        .find(|t, id| {
            let (_, sc) = r.app().current_scene().unwrap();
            matches!(t, IdTarget::Net { .. })
                && sc.mark(id).is_some()
                && sc.reference_seeds(id).iter().any(|s| s.name == "dead")
        })
        .expect("stub of dead");
    r.event(CanvasEvent::Click(dead));
    let c = r.code();
    assert_eq!(
        marks(&entries(&c, "top", Section::Declaration)),
        [(11, "dead".into())]
    );
    assert_eq!(c.entries().count(), 1);
}

#[test]
fn trace_driver_rows_point_to_the_driving_statement_of_the_right_net() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TOP, "top");
    let mut r = live(&w);
    let driver = |r: &Rig| {
        let t = r.app().trace.as_ref().unwrap();
        let rows = &t.result.as_ref().unwrap().rows;
        rows.iter()
            .filter(|x| x.role == RowRole::Driver && x.direct)
            .map(|x| (x.label.clone(), x.line, x.col))
            .collect::<Vec<_>>()
    };
    // `t` and `r` are driven by one process: the row names r and its statement, not t's
    r.click("r");
    assert_eq!(driver(&r), [("top.r (process)".to_owned(), 19, 5)]);
    // not the declaration of the port (line 7) but the assign
    r.click("z");
    assert_eq!(driver(&r), [("top.z (assign)".to_owned(), 15, 10)]);
    r.app_mut().dispatch(Action::SetTraceRows(true));
    r.frames(3);
    r.h.get_by_label_contains("driver  top.z (assign)");
}

#[test]
fn a_bundle_lets_the_user_pick_a_member() {
    if !have_slang() {
        return;
    }
    let w = Work::new(BUS, "bus");
    let mut r = live(&w);
    let pill = r
        .find(|t, _| matches!(t, IdTarget::Bundle { inst: Some(_), .. }))
        .expect("a bundle pill");
    r.event(CanvasEvent::Click(pill));
    let names: Vec<String> = {
        let t = r.app().trace.as_ref().unwrap();
        let s = &t.result.as_ref().unwrap().signals;
        s.iter().map(|s| s.0.clone()).collect()
    };
    assert_eq!(names.len(), 5, "{names:?}");
    let declared = |r: &Rig| {
        let c = r.code();
        entries(&c, "bus", Section::Declaration)
            .iter()
            .map(|e| e.net.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(declared(&r), [names[0].clone()]);
    r.h.get_by_label(&names[3]).click();
    r.frames(5);
    assert_eq!(declared(&r), [names[3].clone()]);
    assert_eq!(r.app().trace.as_ref().unwrap().member, 3);
    // the thick wire between the boxes offers the same
    let edge = r
        .find(|t, _| matches!(t, IdTarget::Edge { .. }))
        .expect("a bundled wire");
    r.event(CanvasEvent::Click(edge));
    let n = r
        .app()
        .trace
        .as_ref()
        .unwrap()
        .result
        .as_ref()
        .unwrap()
        .signals
        .len();
    assert_eq!(n, 5);
    r.app_mut().pick_member(4);
    r.frames(5);
    assert_eq!(r.code().groups[0].path, "bus");
    assert_eq!(declared(&r).len(), 1);
}

#[test]
fn rails_and_pins_of_unresolved_instances_have_code() {
    if !have_slang() {
        return;
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let w = Work::new("", "mc_top");
    let mut r = rig_with(Session::default(), None);
    r.start(w.source(vec![fixtures.join("missing_child/top.sv")]));
    r.ready();
    let ghost = r
        .find(|t, _| matches!(t, IdTarget::GhostPort { name, .. } if name == "in"))
        .expect("ghost pin");
    r.event(CanvasEvent::Click(ghost));
    let c = r.code();
    assert!(c.entries().any(|e| e.what.contains("u_ghost")), "{c:#?}");

    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures.join("mini_riscv"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort_by_key(|p| (!p.ends_with("rv_pkg.sv"), p.clone()));
    let w = Work::new("", "rv_top");
    let mut r = rig_with(Session::default(), None);
    r.start(w.source(files));
    r.ready();
    let rail = r
        .find(|t, _| matches!(t, IdTarget::Net { rail: true, .. }))
        .expect("a rail");
    r.event(CanvasEvent::Click(rail));
    let c = r.code();
    assert!(
        c.groups.len() > 2,
        "followed into children: {}",
        c.groups.len()
    );
    assert!(c.entries().any(|e| e.what.starts_with("sensitivity")));
}

#[test]
fn files_changed_since_the_build_are_marked_and_a_new_version_is_read_afresh() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TOP, "top");
    let mut r = live(&w);
    r.click("u_leaf.d");
    let before = r.code();
    // the same content again is not a change
    w.write(TOP);
    r.app_mut().refresh_code();
    r.frames(4);
    assert_eq!(r.code(), before);
    // a half-typed edit is held back: what is shown is marked
    let broken = TOP.replace(
        "  leaf u_leaf (.clk(clk), .d(sum), .cin(), .q(y), .co(n));",
        "  leaf u_leaf (.clk(clk), .d(sum)",
    );
    w.write(&broken);
    r.until("the code to be marked", |a| {
        a.code()
            .is_some_and(|c| c.entries().any(|e| e.snippet.state == FileState::Changed))
    });
    assert!(r.app().trace.is_some(), "nothing is blanked");
    r.frames(4);
    r.h.get_by_label_contains("Files changed since build");
    // a good version with every line moved down: read again, no mark, same panel
    r.save(&w, &format!("// moved\n// down\n{TOP}"));
    let after = r.code();
    assert_eq!(
        marks(&entries(&after, "top", Section::Drivers)),
        [(14, "sum".into())]
    );
    assert!(
        after
            .entries()
            .all(|e| e.snippet.state == FileState::Current)
    );
}

#[test]
fn a_prebuilt_design_marks_files_saved_after_it_was_built() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TOP, "top");
    let db = w.root().join("db");
    let out = rtlv_frontend::build_design(
        &rtlv_frontend::SlangConfig {
            files: vec![w.file()],
            top: Some("top".into()),
            ..Default::default()
        },
        &db,
    )
    .unwrap();
    let mut r = rig_with(Session::default(), None);
    r.start(Source::Design(out.index_path));
    r.ready();
    r.click("u_leaf.d");
    assert!(
        r.code()
            .entries()
            .all(|e| e.snippet.state == FileState::Current)
    );
    std::thread::sleep(Duration::from_millis(30));
    w.write(&format!("// edited\n{TOP}"));
    // coming back to the window reads the files again
    r.h.input_mut().events.push(Event::WindowFocused(true));
    r.frames(4);
    assert!(
        r.code()
            .entries()
            .all(|e| e.snippet.state == FileState::Changed)
    );
}

fn issue(r: &Rig, name: &str) -> Issue {
    let d = r.app().design_issues().expect("design issues");
    d.issues
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("no issue {name}: {:#?}", d.issues))
        .clone()
}

#[test]
fn the_issues_list_counts_sorts_navigates_expands_and_highlights() {
    if !have_slang() {
        return;
    }
    let w = Work::new(MANY, "many");
    let session = w.root().join("session.json");
    let mut r = rig_with(Session::default(), Some(session.clone()));
    r.start(w.source(vec![w.file()]));
    r.ready();
    let here = r.app().module_issues().expect("module issues").clone();
    assert_eq!(here.issues.len(), 8, "{here:#?}");
    r.h.get_by_label("Issues (8)").click();
    r.frames(5);
    r.h.get_by_label("This module (8)");
    r.h.get_by_label("0 warnings, 8 notes");
    r.h.get_by_label("Whole design (10)").click();
    r.frames(5);
    let all = r.app().design_issues().unwrap().clone();
    assert_eq!(all.issues[0].severity, Severity::Warning, "warnings first");
    assert_eq!(all.issues[0].kind, IssueKind::OpenInput);
    r.h.get_by_label("1 warning, 9 notes");

    // an unused net hidden in the merged stub: the stub expands and the net lights
    let n3 = issue(&r, "n3");
    r.h.get_by_label(&issue_label(&n3)).click();
    r.frames(10);
    assert!(
        r.app()
            .state
            .session
            .bundle_expanded
            .iter()
            .any(|k| k.1 == "dense:<unconnected>"),
        "{:?}",
        r.app().state.session.bundle_expanded
    );
    let sc = r.app().current_scene().unwrap().1.clone();
    let found = sc.locate(&n3).unwrap();
    assert!(found.expand.is_empty() && !found.ids.is_empty());
    {
        let f = r.fake.lock().unwrap();
        let lit: std::collections::HashSet<Id> = found.ids.iter().copied().collect();
        assert_eq!(f.highlight, lit);
        assert_eq!(f.framed.last().unwrap().items, found.ids);
        assert_eq!(f.selection, Some(found.ids[0]));
    }
    // the stub can be merged again from its trace panel
    r.event(CanvasEvent::Click(found.ids[0]));
    assert!(r.app().issue_focus().is_none());
    r.h.get_by_label("Collapse unused signals").click();
    r.frames(6);
    r.app_mut().close_trace();

    // an issue two levels down: the module is entered
    let spare = issue(&r, "u_sink.spare");
    r.h.get_by_label(&issue_label(&spare)).click();
    r.frames(10);
    assert_eq!(r.app().state.focus(), &vec![0]);
    let pin = r.item("u_sink.spare");
    assert!(r.fake.lock().unwrap().highlight.contains(&pin));
    // the highlight survives a rebuild of the view and ends with Esc
    r.app_mut().dispatch(Action::ToggleGlobals);
    r.frames(8);
    assert!(r.highlight_len() > 0);
    r.h.press_key(egui::Key::Escape);
    r.frames(4);
    assert_eq!(r.highlight_len(), 0);

    // the markers toggle controls markers, stubs and the list, and is remembered
    r.h.get_by_label("View").click();
    r.frames(2);
    r.h.get_by_label("Unconnected markers").click();
    r.frames(8);
    assert!(!r.app().state.session.markers);
    assert!(!Session::load(&session).0.markers);
    assert!(!r.app().issues_shown());
    assert!(r.h.query_by_label_contains("Whole design").is_none());
    let sc = r.app().current_scene().unwrap().1.clone();
    assert_eq!(sc.marks().count(), 0);
    r.app_mut().dispatch(Action::ToggleMarkers);
    r.frames(8);
    assert!(r.app().current_scene().unwrap().1.marks().count() > 0);
}

#[test]
fn hovering_a_marker_explains_it() {
    if !have_slang() {
        return;
    }
    let w = Work::new(TOP, "top");
    let mut r = rig_of(
        App::new(Box::new(RenderCanvas::headless()), Session::default(), None),
        Arc::default(),
    );
    r.start(w.source(vec![w.file()]));
    r.ready();
    r.frames(60);
    let pin = r.item("u_leaf.cin");
    let text = r.app().mark_text(pin).expect("a marker");
    assert!(
        text.starts_with("Warning: ") && text.contains("open"),
        "{text}"
    );
    assert!(r.app().mark_text(r.item("u_leaf.d")).is_none());
    let at = r.app().item_screen_rect("u_leaf.cin").expect("on screen");
    r.h.input_mut()
        .events
        .push(Event::PointerMoved(at.center()));
    r.frames(20);
    r.h.get_by_label(&text);
}

#[test]
fn an_open_pin_shows_up_in_a_live_session_and_goes_when_fixed() {
    if !have_slang() {
        return;
    }
    let fixed = TOP.replace(".cin()", ".cin(a[2])");
    let w = Work::new(&fixed, "top");
    let mut r = live(&w);
    r.app_mut().show_issues(true);
    r.frames(4);
    let open = |r: &Rig| {
        let m = r.app().module_issues().expect("never blank");
        m.issues.iter().any(|i| i.name == "u_leaf.cin")
    };
    assert!(!open(&r));
    r.save(&w, TOP);
    assert!(open(&r));
    assert!(
        r.app()
            .design_issues()
            .unwrap()
            .issues
            .iter()
            .any(|i| i.name == "u_leaf.cin")
    );
    let i = issue(&r, "u_leaf.cin");
    r.app_mut().focus_issue(i);
    r.frames(6);
    assert!(r.highlight_len() > 0);
    r.save(&w, &fixed);
    assert!(!open(&r));
    assert!(
        r.app().issue_focus().is_none(),
        "nothing of the old version is kept"
    );

    // an added unused net is a stub: it can be marked as new and framed
    r.app_mut().show_issues(false);
    r.app_mut().set_follow_quiet(Duration::ZERO);
    r.save(
        &w,
        &fixed.replace("  logic dead;\n", "  logic dead, fresh;\n"),
    );
    let stub = r
        .find(|t, id| {
            let (_, sc) = r.app().current_scene().unwrap();
            matches!(t, IdTarget::Net { .. })
                && sc.reference_seeds(id).iter().any(|s| s.name == "fresh")
        })
        .expect("stub of the new net");
    assert!(
        r.app().new_marks().contains(&stub),
        "{:?}",
        r.app().new_marks()
    );
    let f = r.fake.lock().unwrap();
    assert!(f.framed.last().is_some_and(|t| t.items.contains(&stub)));
}

#[test]
fn layout_orders_are_kept_over_expanding_and_swapping_and_can_be_reset() {
    if !have_slang() {
        return;
    }
    let w = Work::new(BUS, "bus");
    let mut r = live(&w);
    assert!(!r.app().can_reset_layout());
    r.app_mut().expand_all_bundles();
    r.frames(8);
    assert!(
        r.app().can_reset_layout(),
        "a hint was passed to the rebuild"
    );
    r.h.get_by_label("Reset layout").click();
    r.frames(8);
    assert!(!r.app().can_reset_layout());
    // a new version is laid out under the order of the old one
    let more = BUS.replace(
        "  mst u_m",
        "  logic other;\n  slv u_t (.psel, .penable, .pwrite, .paddr, .pwdata, .seen(other));\n  mst u_m",
    );
    r.save(&w, &more);
    assert!(r.app().can_reset_layout());
    r.app_mut().reset_layout();
    r.frames(8);
    assert!(!r.app().can_reset_layout());
}
