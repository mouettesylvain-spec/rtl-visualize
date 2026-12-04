//! T14 interaction tests: panels never blank while refreshing, trace highlight across re-layouts,
//! same-named bundles, convention file safety, the globals checkbox, net search hits and "open in
//! editor". Slang-backed tests skip without slang. Nothing here touches the user's configuration
//! directory or starts a real editor.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::{CanvasEvent, FakeCanvas, FakeState, RenderCanvas, ViewInfo};
use rtlv_app::editor::{Editor, EditorAction, Layer, RuleDraft};
use rtlv_app::launch::EditorKind;
use rtlv_app::pipeline::Source;
use rtlv_app::state::{Action, Session};
use rtlv_db::Design;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};

struct Built {
    _dir: tempfile::TempDir,
    index: PathBuf,
}

fn build(sv: &str, top: &str) -> Option<Built> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.sv");
    std::fs::write(&file, sv).unwrap();
    let out = build_design(
        &SlangConfig {
            files: vec![file],
            top: Some(top.into()),
            ..Default::default()
        },
        &dir.path().join("db"),
    )
    .expect("build_design");
    Some(Built {
        index: out.index_path,
        _dir: dir,
    })
}

/// A parent and child joined by an APB and a stream bundle that share the prefix `s_`, plus a
/// plain internal net and a clock.
const BUSES: &str = r#"
module src (input logic clk_i,
            output logic s_psel, output logic s_penable, output logic s_pwrite,
            output logic [7:0] s_paddr, output logic [7:0] s_pwdata, input logic s_pready,
            input logic [7:0] s_prdata,
            output logic s_tvalid, output logic [7:0] s_tdata, output logic s_tlast,
            input logic s_tready);
  assign s_psel = clk_i;
  assign s_penable = clk_i;
  assign s_pwrite = clk_i;
  assign s_paddr = s_prdata;
  assign s_pwdata = s_prdata;
  assign s_tvalid = s_pready;
  assign s_tdata = s_prdata;
  assign s_tlast = s_tready;
endmodule
module snk (input logic clk_i,
            input logic s_psel, input logic s_penable, input logic s_pwrite,
            input logic [7:0] s_paddr, input logic [7:0] s_pwdata, output logic s_pready,
            output logic [7:0] s_prdata,
            input logic s_tvalid, input logic [7:0] s_tdata, input logic s_tlast,
            output logic s_tready, output logic lonely);
  assign s_pready = s_psel & s_penable & s_pwrite;
  assign s_prdata = s_paddr ^ s_pwdata ^ s_tdata;
  assign s_tready = s_tvalid & s_tlast;
  assign lonely = clk_i;
endmodule
module top (input logic clk_i, output logic seen);
  logic psel, penable, pwrite, pready, tvalid, tlast, tready, handshake_q;
  logic [7:0] paddr, pwdata, prdata, tdata;
  src u_src (.clk_i, .s_psel(psel), .s_penable(penable), .s_pwrite(pwrite), .s_paddr(paddr),
             .s_pwdata(pwdata), .s_pready(pready), .s_prdata(prdata), .s_tvalid(tvalid),
             .s_tdata(tdata), .s_tlast(tlast), .s_tready(tready));
  snk u_snk (.clk_i, .s_psel(psel), .s_penable(penable), .s_pwrite(pwrite), .s_paddr(paddr),
             .s_pwdata(pwdata), .s_pready(pready), .s_prdata(prdata), .s_tvalid(tvalid),
             .s_tdata(tdata), .s_tlast(tlast), .s_tready(tready), .lonely(handshake_q));
  assign seen = handshake_q;
  wire solo_net;
  talker u_talker (.say(solo_net));
  hearer u_hearer (.hear(solo_net));
endmodule
module talker (output logic say);
  assign say = 1'b1;
endmodule
module hearer (input logic hear);
endmodule
"#;

struct Rig {
    h: Harness<'static, App>,
    fake: Arc<Mutex<FakeState>>,
}

fn rig_with(session: Session) -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    let app = App::new(Box::new(canvas), session, None);
    let h = Harness::builder()
        .with_size(vec2(1400.0, 1100.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    Rig { h, fake }
}

fn rig() -> Rig {
    rig_with(Session::default())
}

impl Rig {
    fn attach(&mut self, index: &Path) {
        let d = Arc::new(Design::open(index).unwrap());
        let ctx = self.h.ctx.clone();
        self.h.state_mut().attach_design(&ctx, d);
        self.settle();
    }
    fn settle(&mut self) {
        for _ in 0..3 {
            self.h.run_steps(2);
            self.h.state_mut().settle(Duration::from_secs(10));
        }
        self.h.run_steps(2);
    }
    fn app(&self) -> &App {
        self.h.state()
    }
    /// Frame by frame, as the window runs, until the background work is done; `check` after
    /// every frame.
    fn frames_until_ready(&mut self, mut check: impl FnMut(&Rig)) {
        for _ in 0..2000 {
            self.h.step();
            check(self);
            if self.app().is_ready() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("never became ready");
    }
    fn assert_filled(&self, what: &str) {
        let p = self.app().info_path();
        assert!(self.app().info_for(&p).is_some(), "{what}: info blanked");
        assert!(
            self.app().bundles_for(&p).is_some(),
            "{what}: bundle list blanked"
        );
        assert!(
            self.h.query_by_label("loading…").is_none(),
            "{what}: the panel shows \"loading\""
        );
    }
}

fn user_rule(name: &str) -> RuleDraft {
    RuleDraft {
        name: name.into(),
        pattern: r"^(?P<pfx>.*?)zz_(?P<sig>a|b)$".into(),
        group_by: "pfx".into(),
        ..RuleDraft::default()
    }
}

#[test]
fn panels_keep_their_content_while_refreshing() {
    let Some(b) = build(BUSES, "top") else { return };
    let mut r = rig();
    r.attach(&b.index);
    r.h.get_by_label("u_snk").click();
    r.settle();
    r.assert_filled("start");
    let key = r.app().bundles_for(&r.app().info_path()).unwrap().bundles[0]
        .key
        .clone();
    for what in [
        "expand",
        "collapse",
        "raw",
        "bundled",
        "globals",
        "rails",
        "convention",
    ] {
        match what {
            "expand" | "collapse" => r.h.get_by_label(&format!("toggle bundle {key}")).click(),
            "raw" | "bundled" => r.h.state_mut().dispatch(Action::ToggleRaw),
            "globals" | "rails" => r.h.state_mut().dispatch(Action::ToggleGlobals),
            _ => {
                r.h.state_mut()
                    .editor_action(EditorAction::Add(Layer::User, user_rule("ZZ")))
                    .unwrap();
            }
        }
        if !matches!(what, "expand" | "collapse") {
            r.assert_filled(what);
        }
        r.frames_until_ready(|r| r.assert_filled(what));
        r.settle();
        r.assert_filled(what);
    }
}

#[test]
fn trace_highlight_does_not_blink_across_a_new_scene() {
    let Some(b) = build(BUSES, "top") else { return };
    let mut r = rig();
    r.attach(&b.index);
    let id = r.app().find_item("u_snk.clk_i").expect("pin");
    r.fake.lock().unwrap().queued.push(CanvasEvent::Click(id));
    r.settle();
    assert!(!r.fake.lock().unwrap().highlight.is_empty(), "traced");
    for what in ["raw", "bundled", "expand all"] {
        let scenes = r.fake.lock().unwrap().scenes;
        r.fake.lock().unwrap().lit_frames.clear();
        if what == "expand all" {
            r.h.state_mut().expand_all_bundles();
        } else {
            r.h.state_mut().dispatch(Action::ToggleRaw);
        }
        r.frames_until_ready(|_| {});
        r.h.step();
        let f = r.fake.lock().unwrap();
        assert!(f.scenes > scenes, "{what}: a new scene arrived");
        assert!(
            f.lit_frames.iter().all(|n| *n > 0),
            "{what}: highlight went out for some frame: {:?}",
            f.lit_frames
        );
    }
    r.h.press_key(Key::Escape);
    r.settle();
    assert!(r.fake.lock().unwrap().highlight.is_empty());
}

#[test]
fn same_named_bundles_of_two_kinds_have_their_own_headers() {
    let Some(b) = build(BUSES, "top") else { return };
    let mut r = rig();
    r.attach(&b.index);
    r.h.get_by_label("u_snk").click();
    r.settle();
    let info = r.app().info_for(&r.app().info_path()).unwrap().clone();
    let grouped: Vec<_> = info
        .ports
        .iter()
        .filter(|g| !g.members.is_empty())
        .collect();
    assert!(grouped.len() >= 2, "{:?}", info.ports);
    let (a, c) = (grouped[0], grouped[1]);
    assert_eq!(a.name, c.name, "two bundles of one name");
    assert_ne!(a.kind, c.kind);
    let header = |r: &Rig, kind: &str| {
        let want = format!("{} [", a.name);
        r.h.query_all_by_label_contains(&want)
            .find(|n| format!("{:?}", n).contains(&format!(" {kind}")))
            .is_some()
    };
    assert!(header(&r, &a.kind) && header(&r, &c.kind));
    // opening one header leaves the other closed
    let member = |r: &Rig, m: &str| r.h.query_all_by_label(m).count();
    let (ma, mc) = (a.members[0].clone(), c.members[0].clone());
    let (before_a, before_c) = (member(&r, &ma), member(&r, &mc));
    r.h.query_all_by_label_contains(&format!(" {}", a.kind))
        .find(|n| format!("{n:?}").contains(&format!("{} [", a.name)))
        .expect("header")
        .click();
    r.settle();
    assert!(member(&r, &ma) > before_a, "{ma} unfolded");
    assert_eq!(member(&r, &mc), before_c, "{mc} stays folded");
}

fn files(dir: &Path) -> (PathBuf, PathBuf) {
    (
        dir.join("user/rtlv-conventions.toml"),
        dir.join("ws/rtlv-conventions.toml"),
    )
}

#[test]
fn changing_the_layer_while_editing_never_overwrites_another_rule() {
    let d = tempfile::tempdir().unwrap();
    let (u, w) = files(d.path());
    let mut r = rig();
    r.h.state_mut()
        .set_convention_files(Some(u.clone()), Some(w.clone()));
    for (l, n) in [(Layer::User, "MINE"), (Layer::Workspace, "OTHER")] {
        r.h.state_mut()
            .editor_action(EditorAction::Add(l, user_rule(n)))
            .unwrap();
    }
    r.h.state_mut().set_editor_open(true);
    r.h.state_mut()
        .set_conventions_tab(rtlv_app::app::ConvTab::User);
    r.settle();
    r.h.get_by_label("edit user MINE").click();
    r.settle();
    r.h.get_by_label("workspace").click();
    r.settle();
    r.h.get_by_label("Copy to workspace").click();
    r.settle();
    let names = |v: &[RuleDraft]| v.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&r.app().editor.workspace), ["OTHER", "MINE"]);
    assert_eq!(names(&r.app().editor.user), ["MINE"], "original kept");
    let back = Editor::new(Some(u), Some(w));
    assert_eq!(names(&back.workspace), ["OTHER", "MINE"]);
}

#[test]
fn deleting_another_rule_while_editing_does_not_redirect_the_update() {
    let d = tempfile::tempdir().unwrap();
    let (u, w) = files(d.path());
    let mut r = rig();
    r.h.state_mut().set_convention_files(Some(u), Some(w));
    for n in ["A", "B", "C"] {
        r.h.state_mut()
            .editor_action(EditorAction::Add(Layer::User, user_rule(n)))
            .unwrap();
    }
    r.h.state_mut().set_editor_open(true);
    r.h.state_mut()
        .set_conventions_tab(rtlv_app::app::ConvTab::User);
    r.settle();
    r.h.get_by_label("edit user B").click();
    r.settle();
    r.h.get_by_label("delete user A").click();
    r.settle();
    r.h.get_by_label("confirm delete user A").click();
    r.settle();
    r.h.state_mut().form.min_members = 5;
    r.settle();
    r.h.get_by_label("Update rule").click();
    r.settle();
    let got: Vec<_> = r
        .app()
        .editor
        .user
        .iter()
        .map(|r| (r.name.as_str(), r.min_members))
        .collect();
    assert_eq!(got, [("B", 5), ("C", 2)]);
}

#[test]
fn delete_asks_for_confirmation_and_writes_a_backup() {
    let d = tempfile::tempdir().unwrap();
    let (u, w) = files(d.path());
    let mut r = rig();
    r.h.state_mut()
        .set_convention_files(Some(u.clone()), Some(w));
    r.h.state_mut()
        .editor_action(EditorAction::Add(Layer::User, user_rule("KEEP")))
        .unwrap();
    r.h.state_mut().set_editor_open(true);
    r.h.state_mut()
        .set_conventions_tab(rtlv_app::app::ConvTab::User);
    r.settle();
    let written = std::fs::read_to_string(&u).unwrap();
    r.h.get_by_label("delete user KEEP").click();
    r.settle();
    assert_eq!(r.app().editor.user.len(), 1, "nothing deleted yet");
    r.h.get_by_label("cancel delete").click();
    r.settle();
    assert!(r.h.query_by_label("confirm delete user KEEP").is_none());
    r.h.get_by_label("delete user KEEP").click();
    r.settle();
    r.h.get_by_label("confirm delete user KEEP").click();
    r.settle();
    assert!(r.app().editor.user.is_empty());
    let bak = u.with_file_name("rtlv-conventions.toml.bak");
    assert_eq!(std::fs::read_to_string(bak).unwrap(), written);
}

#[test]
fn a_layer_file_that_does_not_parse_is_never_written() {
    let d = tempfile::tempdir().unwrap();
    let (u, w) = files(d.path());
    std::fs::create_dir_all(u.parent().unwrap()).unwrap();
    let broken = "# hours of work\nschema_version = 1\n[[bundle]\n";
    std::fs::write(&u, broken).unwrap();
    let mut r = rig();
    r.h.state_mut()
        .set_convention_files(Some(u.clone()), Some(w.clone()));
    r.h.state_mut().set_editor_open(true);
    r.settle();
    r.h.get_by_label_contains("user file is read-only");
    for a in [
        EditorAction::Add(Layer::User, user_rule("N")),
        EditorAction::CopyToUser("APB".into()),
        EditorAction::Import(Layer::User, "schema_version = 1\n".into()),
    ] {
        let e = r.h.state_mut().editor_action(a).unwrap_err();
        assert!(e.contains("read-only"), "{e}");
        assert_eq!(std::fs::read_to_string(&u).unwrap(), broken);
    }
    // the other layer still works
    r.h.state_mut()
        .editor_action(EditorAction::Add(Layer::Workspace, user_rule("W")))
        .unwrap();
    r.settle();
    r.h.get_by_label_contains("user file is read-only");
    // a file broken (or changed) behind our back is not overwritten either
    std::fs::write(&w, broken).unwrap();
    assert!(
        r.h.state_mut()
            .editor_action(EditorAction::Add(Layer::Workspace, user_rule("X")))
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&w).unwrap(), broken);
    // fixing the file and reloading makes it writable again
    std::fs::write(&u, "schema_version = 1\n").unwrap();
    r.settle();
    r.h.get_by_label("Reload files").click();
    r.settle();
    r.h.state_mut()
        .editor_action(EditorAction::Add(Layer::User, user_rule("N")))
        .unwrap();
}

#[test]
fn globals_checkbox_says_what_it_does() {
    let mut r = rig();
    r.h.run_steps(2);
    r.h.get_by_label("View").click();
    r.h.run_steps(2);
    assert!(r.h.query_by_label("Show global nets").is_none());
    assert!(r.app().state.session.show_globals);
    r.h.get_by_label("Clock/reset as rails").click();
    r.h.run_steps(3);
    assert!(
        !r.app().state.session.show_globals,
        "unchecked: plain wires"
    );
}

#[test]
fn search_hit_on_a_net_highlights_the_net() {
    let Some(b) = build(BUSES, "top") else { return };
    let mut r = rig();
    r.attach(&b.index);
    // a net drawn as a wire, from the module itself and from inside a child; then one that
    // only logic reads, so no wire of its own is drawn
    for (name, drawn, from) in [
        ("solo_net", true, None),
        ("solo_net", true, Some(vec![0])),
        ("handshake_q", false, None),
    ] {
        r.h.state_mut().close_trace();
        r.h.state_mut().dispatch(Action::Breadcrumb(0));
        if let Some(p) = from {
            r.h.state_mut().dispatch(Action::Dive(p));
        }
        r.settle();
        r.h.press_key_modifiers(Modifiers::COMMAND, Key::K);
        r.settle();
        r.h.state_mut()
            .dispatch(Action::SetSearchQuery(name.into()));
        r.settle();
        let i = r
            .app()
            .state
            .search
            .results
            .iter()
            .position(|e| e.kind == "net")
            .expect("a net hit");
        r.h.state_mut().dispatch(Action::SearchMove(i as i32));
        r.h.state_mut().dispatch(Action::SearchAccept);
        r.settle();
        assert!(r.app().state.focus().is_empty(), "{name}: owning module");
        let t = r.app().trace.as_ref().expect("the net is traced");
        let res = t.result.as_ref().expect("result");
        assert_eq!(res.what, "net");
        assert!(res.seed.ends_with(name), "{}", res.seed);
        let lit = r.fake.lock().unwrap().highlight.clone();
        assert!(!lit.is_empty(), "{name}: lit");
        if drawn {
            let sel = r.fake.lock().unwrap().selection;
            assert!(sel.is_some_and(|s| lit.contains(&s)), "{name}: {sel:?}");
        } else {
            let pin = r.app().find_item("u_snk.lonely").expect("pin");
            assert!(lit.contains(&pin), "{name}: {lit:?}");
        }
    }
}

// ---------------------------------------------------------------- zoom to dive

/// `top` with one instance `u` of a module with 60 port rows; `inner` fills it with instances.
fn tall(with_instances: bool) -> String {
    let ports: Vec<String> = (0..60)
        .map(|i| format!("input logic in_signal_{i}_x{i}"))
        .collect();
    let body = if with_instances {
        "  leaf u_a (.a(in_signal_0_x0));\n  leaf u_b (.a(in_signal_1_x1));"
    } else {
        "  logic q;\n  assign q = in_signal_0_x0;"
    };
    format!(
        "module leaf (input logic a);\nendmodule\nmodule big ({});\n{body}\nendmodule\n\
         module top ();\n  big u ();\nendmodule\n",
        ports.join(", "),
    )
}

struct Canvas {
    h: Harness<'static, App>,
}

impl Canvas {
    fn new(index: &Path) -> Canvas {
        let app = App::new(Box::new(RenderCanvas::headless()), Session::default(), None);
        let h = Harness::builder()
            .with_size(vec2(1400.0, 850.0))
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(600)
            .build_state(|ctx, app: &mut App| app.ui(ctx), app);
        let mut c = Canvas { h };
        let d = Arc::new(Design::open(index).unwrap());
        let ctx = c.h.ctx.clone();
        c.h.state_mut().attach_design(&ctx, d);
        c.settle();
        c
    }
    fn settle(&mut self) {
        for _ in 0..4 {
            self.h.run_steps(2);
            self.h.state_mut().settle(Duration::from_secs(10));
        }
        self.h
            .try_run()
            .unwrap_or_else(|e| panic!("the UI must come to rest: {e}"));
    }
    fn view(&self) -> ViewInfo {
        self.h.state().view_info().expect("camera")
    }
    fn depth(&self) -> usize {
        self.h.state().state.focus().len()
    }
    fn event(&mut self, e: Event) {
        self.h.input_mut().events.push(e);
        self.h.step();
    }
    /// A point of the box `u` near the middle of the screen.
    fn on_box(&self) -> Pos2 {
        let r = self.h.state().item_screen_rect("u").expect("box u");
        pos2(
            r.center().x.clamp(300.0, 1050.0),
            425f32.clamp(r.top() + 8.0, r.bottom() - 8.0),
        )
    }
    fn wheel(&mut self, p: Pos2, lines: f32) {
        self.event(Event::PointerMoved(p));
        self.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, lines),
            modifiers: Modifiers::NONE,
        });
        self.settle();
    }
    fn button(&mut self, p: Pos2, pressed: bool) {
        self.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    fn hinted(&self) -> bool {
        let shown = self
            .h
            .query_by_label_contains("Keep scrolling to enter")
            .is_some();
        assert_eq!(shown, self.view().enter_hint);
        shown
    }
    /// Wheel into `u` until the hint shows; returns the notches used.
    fn zoom_to_hint(&mut self) -> usize {
        for k in 1..60 {
            self.wheel(self.on_box(), 1.0);
            assert_eq!(self.depth(), 0, "entered without a hint, notch {k}");
            if self.hinted() {
                return k;
            }
        }
        panic!("no hint: {:?}", self.view());
    }
    /// Wheel into `u` until it is entered; returns the notches used.
    fn zoom_to_enter(&mut self) -> usize {
        for k in 1..30 {
            self.wheel(self.on_box(), 1.0);
            if self.depth() == 1 {
                return k;
            }
        }
        panic!("never entered: {:?}", self.view());
    }
}

#[test]
fn a_tall_block_is_read_and_panned_before_zooming_enters_it() {
    let Some(b) = build(&tall(true), "top") else {
        return;
    };
    let mut c = Canvas::new(&b.index);
    c.zoom_to_hint();
    let v = c.view();
    assert!(v.zoom >= 0.9, "labels readable: {v:?}");
    let r = c.h.state().item_screen_rect("u").unwrap();
    assert!(r.height() >= 0.75 * v.viewport_px[1], "{r:?} {v:?}");
    // pan over empty canvas beside the box: no dive
    let from = pos2(r.left() - 40.0, 420.0);
    assert!(from.x > 240.0, "empty canvas beside the box: {r:?}");
    c.event(Event::PointerMoved(from));
    c.button(from, true);
    for k in 1..=6 {
        c.event(Event::PointerMoved(from + vec2(0.0, -25.0 * k as f32)));
    }
    c.button(from + vec2(0.0, -150.0), false);
    c.settle();
    assert_eq!(c.depth(), 0, "panning never dives");
    assert!((c.view().target[1] - v.target[1]).abs() > 20.0, "panned");
    let k = c.zoom_to_enter();
    assert!(k >= 2, "further scrolling was needed: {k}");
    assert!(!c.hinted());
    // zooming out goes up, and zooming straight back in does not bounce into the module
    for _ in 0..40 {
        c.wheel(pos2(700.0, 425.0), -1.0);
        if c.depth() == 0 {
            break;
        }
    }
    assert_eq!(c.depth(), 0, "zoomed out");
    c.wheel(c.on_box(), 1.0);
    assert_eq!(c.depth(), 0);
}

#[test]
fn a_module_without_instances_is_never_entered_by_zooming() {
    let Some(b) = build(&tall(false), "top") else {
        return;
    };
    let mut c = Canvas::new(&b.index);
    for k in 0..45 {
        c.wheel(c.on_box(), 1.0);
        assert_eq!(c.depth(), 0, "notch {k}");
        assert!(!c.hinted());
    }
    assert!(c.view().zoom > 1.5, "{:?}", c.view());
    // double-click still enters
    let p = c.on_box();
    c.h.run_steps(30);
    c.event(Event::PointerMoved(p));
    for _ in 0..2 {
        c.button(p, true);
        c.button(p, false);
    }
    c.settle();
    assert_eq!(c.depth(), 1);
}

// ---------------------------------------------------------------- open in editor

/// A stand-in editor: a script writing its arguments, one per line, to `out`.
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
            "editor = \"custom\"\ncustom = [\"/bin/sh\", \"{}\", \"{{file}}\", \"{{line}}\", \"{{col}}\", \"a b;$HOME\"]\n",
            script.display()
        ),
    )
    .unwrap();
    (config, out)
}

/// Build `hier.sv` through the app from a relative path, as a command line would.
fn started(r: &mut Rig, cache: &Path) {
    let ctx = r.h.ctx.clone();
    r.h.state_mut().start(
        &ctx,
        Source::Sv {
            files: vec!["../../tests/fixtures/hier.sv".into()],
            filelists: Vec::new(),
            incdirs: Vec::new(),
            defines: Vec::new(),
            top: "top".into(),
            cache: cache.to_owned(),
        },
    );
    for _ in 0..3000 {
        r.h.step();
        if r.app().is_ready() {
            r.settle();
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("build never finished: {:?}", r.app().state.build);
}

fn wait_notice(r: &mut Rig, start: &str) -> String {
    for _ in 0..1000 {
        r.h.step();
        if let Some(n) = &r.app().notice
            && n.starts_with(start)
        {
            return n.clone();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no `{start}` notice: {:?}", r.app().notice);
}

fn args_of(out: &Path) -> Vec<String> {
    std::fs::read_to_string(out)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn open_in_editor_from_the_info_panel_and_trace_rows() {
    if SlangRunner::locate().is_err() {
        eprintln!("SKIP: slang not available");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let (config, out) = fake_editor(d.path());
    let mut r = rig();
    r.h.state_mut().set_editor_config(Some(config.clone()));
    assert_eq!(r.app().editor_choice(), EditorKind::Custom);
    started(&mut r, &d.path().join("cache"));
    r.h.get_by_label("u_mid").click();
    r.settle();
    r.h.get_by_label("Open source in editor").click();
    r.settle();
    wait_notice(&mut r, "opened ");
    let a = args_of(&out);
    let file = Path::new(&a[0]);
    assert!(file.is_absolute() && file.exists(), "{a:?}");
    assert!(a[0].ends_with("hier.sv"), "{a:?}");
    assert!(a[1].parse::<u32>().unwrap() > 1, "{a:?}");
    assert_eq!(a[2], "1");
    assert_eq!(a[3], "a b;$HOME", "no shell touches the arguments");

    // a trace row carries line and column
    std::fs::remove_file(&out).unwrap();
    let id = r.app().find_item("a").expect("port a");
    r.fake.lock().unwrap().queued.push(CanvasEvent::Click(id));
    r.settle();
    let row = r
        .app()
        .trace
        .as_ref()
        .unwrap()
        .result
        .as_ref()
        .unwrap()
        .rows[0]
        .clone();
    assert!(row.col > 0, "{row:?}");
    let focus = r.app().state.focus().clone();
    r.h.get_by_label("Drivers and loads").click();
    r.settle();
    r.h.query_all_by_label(&format!("open {}:{} in editor", row.file, row.line))
        .next()
        .expect("open button")
        .click();
    r.settle();
    wait_notice(&mut r, "opened ");
    let a = args_of(&out);
    assert_eq!(
        (a[1].clone(), a[2].clone()),
        (row.line.to_string(), row.col.to_string())
    );
    assert_eq!(
        r.app().state.focus(),
        &focus,
        "the row itself was not followed"
    );

    // a failing editor: the location is copied and the reason shown
    std::fs::write(
        &config,
        "editor = \"custom\"\ncustom = [\"/no/such/editor\", \"{file}\"]\n",
    )
    .unwrap();
    r.h.get_by_label("Open source in editor").click();
    r.settle();
    let n = wait_notice(&mut r, "location copied");
    assert!(n.contains("/no/such/editor"), "{n}");
    r.h.run_steps(2);
    r.h.get_by_label_contains("cannot run `/no/such/editor`");
    let copied = r.app().last_copied.clone().unwrap();
    assert!(copied.contains("hier.sv:"), "{copied}");
    // a source that cannot be found
    r.h.state_mut().open_in_editor("nowhere/gone.sv", 3, 2);
    r.h.run_steps(2);
    let n = r.app().notice.clone().unwrap();
    assert!(n.contains("not found"), "{n}");
    assert_eq!(r.app().last_copied.as_deref(), Some("nowhere/gone.sv:3:2"));

    // the View menu picks the editor and records it
    r.h.get_by_label("View").click();
    r.h.run_steps(2);
    r.h.get_by_label("Neovim").click();
    r.h.run_steps(3);
    assert_eq!(r.app().editor_choice(), EditorKind::Neovim);
    let text = std::fs::read_to_string(&config).unwrap();
    assert!(text.contains("editor = \"neovim\""), "{text}");
    assert!(text.contains("/no/such/editor"), "the rest is kept: {text}");
}
