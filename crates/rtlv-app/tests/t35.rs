//! T35: the testbench view in the viewer (ADR-0013, doc 06 "Testbench view") on the `uvm_apb`
//! fixture: test switch, the virtual interface jump both ways, the simulator dump overlay
//! (load / reload / invalid / remove, dump alone), component search, a live edit adding an
//! agent (NEW marker, follow edits), moved blocks that survive a restart, and no testbench
//! without UVM. Skips without slang or `RTLV_UVM_HOME`. Never touches the user's config.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Event, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::{FakeCanvas, FakeState, RenderCanvas};
use rtlv_app::pipeline::Source;
use rtlv_app::state::{Action, Session};
use rtlv_db::{Design, Presence};
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};

const FILES: [&str; 4] = ["apb_if.sv", "apb_slave.sv", "apb_pkg.sv", "tb_top.sv"];
const ENV: &str = "uvm_test_top.env";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/uvm_apb")
}

fn uvm_home() -> Option<PathBuf> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    match std::env::var_os("RTLV_UVM_HOME") {
        Some(u) => Some(PathBuf::from(u)),
        None => {
            eprintln!("SKIP: RTLV_UVM_HOME not set");
            None
        }
    }
}

struct Built {
    dir: tempfile::TempDir,
    index: PathBuf,
}

/// The fixture copied into a temporary directory and built with UVM.
fn build() -> Option<Built> {
    let uvm = uvm_home()?;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    for f in FILES {
        std::fs::copy(fixture().join(f), src.join(f)).unwrap();
    }
    let out = build_design(
        &SlangConfig {
            files: FILES.iter().map(|f| src.join(f)).collect(),
            top: Some("tb_top".into()),
            uvm: Some(uvm),
            ..Default::default()
        },
        &dir.path().join("db"),
    )
    .expect("build_design");
    Some(Built {
        index: out.index_path,
        dir,
    })
}

struct Rig {
    h: Harness<'static, App>,
    fake: Option<Arc<Mutex<FakeState>>>,
}

fn harness(app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(600)
        .build_state(|ctx, app: &mut App| app.ui(ctx), app)
}

fn rig(session: Session, session_path: Option<PathBuf>) -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    Rig {
        h: harness(App::new(Box::new(canvas), session, session_path)),
        fake: Some(fake),
    }
}

fn gpu_rig(project: &Path) -> Rig {
    let mut app = App::new(Box::new(RenderCanvas::headless()), Session::default(), None);
    app.set_project_dir(Some(project.to_path_buf()));
    Rig {
        h: harness(app),
        fake: None,
    }
}

impl Rig {
    fn attach(&mut self, index: &Path) {
        let d = Arc::new(Design::open(index).unwrap());
        let ctx = self.h.ctx.clone();
        self.h.state_mut().attach_design(&ctx, d);
        self.settle();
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
    fn app(&self) -> &App {
        self.h.state()
    }
    fn app_mut(&mut self) -> &mut App {
        self.h.state_mut()
    }
    fn fake(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.fake.as_ref().unwrap().lock().unwrap()
    }
    fn label(&self, l: &str) -> bool {
        self.h.query_by_label_contains(l).is_some()
    }
    fn click(&mut self, l: &str) {
        self.h.get_by_label(l).click();
        self.settle();
    }
    fn class_of(&self, path: &str) -> String {
        self.app()
            .tb_tree()
            .unwrap()
            .node(path)
            .unwrap()
            .class
            .clone()
    }
    fn event(&mut self, e: Event) {
        self.h.input_mut().events.push(e);
        self.h.step();
    }
    fn button(&mut self, p: Pos2, pressed: bool) {
        self.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.h.run_steps(30);
        self.event(Event::PointerMoved(from));
        self.button(from, true);
        for k in 1..=8 {
            self.event(Event::PointerMoved(from.lerp(to, k as f32 / 8.0)));
        }
        self.h.run_steps(12);
        self.button(to, false);
        self.settle();
    }
    fn world(&self, key: &str) -> [f32; 4] {
        self.app()
            .tb_scene()
            .unwrap()
            .item_rect(key)
            .unwrap_or_else(|| panic!("no item {key}"))
    }
}

#[test]
fn test_switch_is_remembered_in_the_session() {
    let Some(b) = build() else { return };
    let session = b.dir.path().join("session.json");
    let mut r = rig(Session::default(), Some(session.clone()));
    r.attach(&b.index);
    assert!(r.app().has_testbench());
    assert!(r.label("Testbench: base_test"), "default test in the tree");
    assert_eq!(
        r.app().tb_tests(),
        vec!["base_test".to_owned(), "override_test".to_owned()]
    );
    assert!(!r.app().testbench_shown(), "the RTL view stays until asked");
    assert_eq!(r.fake().testbench, None);

    r.click("Testbench: base_test");
    assert!(r.app().testbench_shown());
    assert_eq!(r.fake().testbench.as_deref(), Some("uvm_test_top"));
    assert_eq!(r.fake().boxes, vec!["env".to_owned()]);
    assert_eq!(r.class_of("uvm_test_top.env.master.drv"), "apb_driver");

    // the test picker
    r.click("test picker");
    r.click("test override_test");
    assert!(r.label("Testbench: override_test"));
    assert_eq!(r.class_of("uvm_test_top.env.master.drv"), "apb_err_driver");
    assert_eq!(
        r.app().state.session.uvm_test.as_deref(),
        Some("override_test")
    );
    assert!(r.app().testbench_shown());

    // a restart with that session shows the same test and the testbench view
    let (s, warn) = Session::load(&session);
    assert!(warn.is_none());
    assert!(s.testbench);
    let mut again = rig(s, None);
    again.attach(&b.index);
    assert!(again.app().testbench_shown());
    assert!(again.label("Testbench: override_test"));
    // `--uvm-test` wins over the session
    again.app_mut().set_uvm_test(Some("base_test".into()));
    again.settle();
    assert!(again.label("Testbench: base_test"));
}

#[test]
fn vif_jump_both_ways_and_navigation() {
    let Some(b) = build() else { return };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    r.app_mut().tb_reveal("uvm_test_top.env.master.drv");
    r.settle();
    assert!(r.app().testbench_shown());
    assert_eq!(r.app().tb_focus(), "uvm_test_top.env.master");
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.master.drv"));
    assert_eq!(r.fake().boxes.len(), 3, "{:?}", r.fake().boxes);
    assert!(r.fake().selection.is_some());
    // info panel per doc 06
    for l in [
        "class apb_driver",
        "Open source in editor",
        "go to uvm_test_top.env.master.sqr.seq_item_export",
    ] {
        assert!(r.label(l), "{l}");
    }
    // a port connection goes to the other end
    r.click("go to uvm_test_top.env.master.sqr.seq_item_export");
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.master.sqr"));
    r.app_mut()
        .tb_select(Some("uvm_test_top.env.master.drv".into()));
    r.settle();

    // to the RTL interface instance
    r.click("Show tb_top.bus in RTL");
    assert!(!r.app().testbench_shown());
    assert_eq!(r.fake().testbench, None, "the RTL scene is back");
    let sel = r
        .app()
        .state
        .selection()
        .cloned()
        .expect("the instance is selected");
    assert_eq!(sel.len(), 1);
    assert!(r.app().state.focus().is_empty());
    // ... which lists the components it is bound to, with the way back
    let back = "show component uvm_test_top.env.master.drv";
    assert!(r.label(back));
    assert!(r.label("show component uvm_test_top.env.snoop.mon"));
    r.click(back);
    assert!(r.app().testbench_shown());
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.master.drv"));

    // dive / up / breadcrumb as for modules
    r.app_mut().dispatch(Action::Up);
    r.settle();
    assert_eq!(r.app().tb_focus(), ENV);
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.master"));
    r.h.press_key(egui::Key::Enter);
    r.settle();
    assert_eq!(r.app().tb_focus(), "uvm_test_top.env.master");
    r.click("breadcrumb uvm_test_top");
    assert_eq!(r.app().tb_focus(), "uvm_test_top");
    // a click on an RTL top goes back to the RTL view
    r.click("tb_top");
    assert!(!r.app().testbench_shown());
}

#[test]
fn overlay_load_reload_invalid_remove_and_dump_alone() {
    let Some(b) = build() else { return };
    let dump = b.dir.path().join("topology.json");
    std::fs::copy(fixture().join("topology_base_test.json"), &dump).unwrap();
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    r.app_mut().set_uvm_topology(Some(dump.clone()));
    r.app_mut().show_testbench();
    r.settle();
    let (s, warn) = r.app().tb_overlay_status().unwrap();
    assert!(
        s.contains("test base_test") && s.contains("0 differences"),
        "{s}"
    );
    assert!(!warn);
    assert!(r.label("Simulator dump: test base_test"));
    let sb = format!("{ENV}.sb");
    assert_eq!(
        r.app().tb_tree().unwrap().node(&sb).unwrap().presence,
        Some(Presence::Confirmed)
    );

    // the file changes: read again (the watcher does this by itself)
    std::thread::sleep(Duration::from_millis(20));
    std::fs::copy(fixture().join("topology_mismatch.json"), &dump).unwrap();
    assert!(r.app_mut().reload_overlay_if_changed());
    r.settle();
    let (s, warn) = r.app().tb_overlay_status().unwrap();
    assert!(
        s.contains("differences") && !s.contains(" 0 differences"),
        "{s}"
    );
    assert!(warn);
    let t = r.app().tb_tree().unwrap().clone();
    assert_eq!(
        t.node(&sb).unwrap().runtime_class.as_deref(),
        Some("apb_strict_scoreboard")
    );
    assert_eq!(
        t.node(&format!("{ENV}.cov")).unwrap().presence,
        Some(Presence::RuntimeOnly)
    );
    assert!(!r.app_mut().reload_overlay_if_changed(), "unchanged");
    // the watcher thread notices a change by itself
    std::thread::sleep(Duration::from_millis(20));
    std::fs::copy(fixture().join("topology_base_test.json"), &dump).unwrap();
    let t0 = Instant::now();
    while !r
        .app()
        .tb_overlay_status()
        .unwrap()
        .0
        .contains("0 differences")
    {
        assert!(t0.elapsed() < Duration::from_secs(10), "not reloaded");
        std::thread::sleep(Duration::from_millis(20));
        r.h.step();
    }

    // an invalid file: the error is shown, the static view stays
    std::fs::write(&dump, "{ not json").unwrap();
    r.app_mut().reload_overlay_if_changed();
    r.settle();
    let (s, warn) = r.app().tb_overlay_status().unwrap();
    assert!(s.contains("Showing the static view") && warn, "{s}");
    assert!(r.app().testbench_shown());
    assert_eq!(r.app().tb_tree().unwrap().node(&sb).unwrap().presence, None);
    // a missing file likewise
    std::fs::remove_file(&dump).unwrap();
    r.app_mut().reload_overlay_if_changed();
    r.settle();
    assert!(
        r.app()
            .tb_overlay_status()
            .unwrap()
            .0
            .contains("file not found")
    );
    // removed through the strip
    r.click("Remove dump");
    assert!(r.app().tb_overlay_status().is_none());
    assert!(!r.label("Simulator dump"));
    assert!(r.app().testbench_shown());

    // a design without a testbench: the dump alone
    let plain = tempfile::tempdir().unwrap();
    let sv = plain.path().join("m.sv");
    std::fs::write(&sv, "module m; endmodule\n").unwrap();
    let out = build_design(
        &SlangConfig {
            files: vec![sv],
            top: Some("m".into()),
            ..Default::default()
        },
        &plain.path().join("db"),
    )
    .unwrap();
    let mut alone = rig(Session::default(), None);
    alone.attach(&out.index_path);
    assert!(!alone.app().has_testbench());
    alone
        .app_mut()
        .set_uvm_topology(Some(fixture().join("topology_override_test.json")));
    alone.settle();
    assert!(alone.app().has_testbench());
    assert!(alone.label("Testbench: override_test"));
    assert!(
        alone
            .app()
            .tb_overlay_status()
            .unwrap()
            .0
            .contains("no static testbench")
    );
    alone.app_mut().show_testbench();
    alone.settle();
    assert_eq!(alone.fake().boxes, vec!["env".to_owned()]);
}

#[test]
fn search_finds_components() {
    let Some(b) = build() else { return };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut().dispatch(Action::SetSearchQuery("sb".into()));
    r.settle();
    let hits = r.app().state.search.results.clone();
    let i = hits
        .iter()
        .position(|e| e.component.as_deref() == Some("uvm_test_top.env.sb"))
        .unwrap_or_else(|| panic!("{hits:?}"));
    assert_eq!(hits[i].kind, "component");
    r.app_mut().dispatch(Action::SearchMove(i as i32));
    r.app_mut().dispatch(Action::SearchAccept);
    r.settle();
    assert!(r.app().testbench_shown());
    assert_eq!(r.app().tb_focus(), ENV);
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.sb"));
    // in the testbench view, components come first; an RTL hit goes back to RTL
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut().dispatch(Action::SetSearchQuery("bus".into()));
    r.settle();
    let hits = r.app().state.search.results.clone();
    let i = hits
        .iter()
        .position(|e| e.component.is_none() && e.label.ends_with("bus"))
        .unwrap_or_else(|| panic!("{hits:?}"));
    r.app_mut().dispatch(Action::SearchMove(i as i32));
    r.app_mut().dispatch(Action::SearchAccept);
    r.settle();
    assert!(!r.app().testbench_shown());
}

#[test]
fn live_edit_adding_an_agent_marks_it_new_and_follows() {
    let Some(uvm) = uvm_home() else { return };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().canonicalize().unwrap().join("src");
    std::fs::create_dir_all(&src).unwrap();
    for f in FILES {
        std::fs::copy(fixture().join(f), src.join(f)).unwrap();
    }
    let mut r = rig(Session::default(), None);
    r.app_mut().set_uvm(Some(uvm));
    let ctx = r.h.ctx.clone();
    r.app_mut().start(
        &ctx,
        Source::Sv {
            files: FILES.iter().map(|f| src.join(f)).collect(),
            filelists: Vec::new(),
            incdirs: Vec::new(),
            defines: Vec::new(),
            top: "tb_top".into(),
            cache: dir.path().join("cache"),
        },
    );
    let until = |r: &mut Rig, what: &str, done: &dyn Fn(&App) -> bool| {
        let t = Instant::now();
        while !done(r.app()) {
            assert!(
                t.elapsed() < Duration::from_secs(90),
                "timed out waiting for {what}: {:?} {:?}",
                r.app().live_info(),
                r.app().notice
            );
            r.h.step();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    until(&mut r, "the design", &|a| {
        a.has_testbench() && a.live_info().is_some_and(|i| !i.building)
    });
    // the user looks at the test top; following an edit goes to the edited class
    r.app_mut().show_testbench();
    r.settle();
    assert_eq!(r.app().tb_focus(), "uvm_test_top");
    let swaps = r.app().live_info().unwrap().swaps;
    let pkg = src.join("apb_pkg.sv");
    let text = std::fs::read_to_string(&pkg).unwrap();
    let edited = text
        .replace(
            "    apb_scoreboard sb;\n",
            "    apb_scoreboard sb;\n    apb_agent      extra;\n",
        )
        .replace(
            "      sb = apb_scoreboard::type_id::create(\"sb\", this);\n",
            "      sb = apb_scoreboard::type_id::create(\"sb\", this);\n      extra = apb_agent::type_id::create(\"extra\", this);\n",
        );
    assert_ne!(edited, text);
    std::fs::write(&pkg, edited).unwrap();
    until(&mut r, "the new version", &|a| {
        a.live_info()
            .is_some_and(|i| i.swaps > swaps && !i.building && !i.pending)
            && a.tb_tree()
                .is_some_and(|t| t.node("uvm_test_top.env.extra").is_some())
    });
    r.settle();
    assert_eq!(
        r.app().tb_focus(),
        ENV,
        "followed to the edited class's component"
    );
    let sc = r.app().tb_scene().unwrap().clone();
    let extra = sc.component_id("uvm_test_top.env.extra").unwrap();
    assert!(r.app().tb_fresh().contains(&extra), "marked NEW");
    assert!(r.fake().new_marks.contains(&extra));
    assert!(
        !r.app()
            .tb_fresh()
            .contains(&sc.component_id("uvm_test_top.env.sb").unwrap())
    );
    assert!(r.fake().boxes.contains(&"extra".to_owned()));
}

#[test]
fn moved_blocks_persist_across_a_restart_undo_and_reset() {
    let Some(b) = build() else { return };
    let project = b.dir.path().join("proj");
    let layout = project.join("rtlv-layout.json");
    let mut r = gpu_rig(&project);
    r.attach(&b.index);
    r.app_mut().tb_dive(ENV);
    r.settle();
    let auto = r.world("sb");
    let other = r.world("master");
    let id = r.app().tb_find_item("sb").unwrap();
    let at = r.app().id_screen_rect(id).unwrap();
    let grab = pos2(at.center().x, at.top() + 6.0);
    r.drag(grab, grab + vec2(60.0, 140.0));
    let moved = r.world("sb");
    assert!((moved[1] - auto[1]).abs() > 50.0, "{auto:?} -> {moved:?}");
    assert_eq!(r.world("master"), other, "the others stay");
    let text = std::fs::read_to_string(&layout).unwrap();
    assert!(
        text.contains("uvm_test_top.env") && text.contains("\"sb\""),
        "{text}"
    );
    assert!(r.app().is_arranged());

    // restart on the same project
    let mut again = gpu_rig(&project);
    again.attach(&b.index);
    again.app_mut().tb_dive(ENV);
    again.settle();
    assert_eq!(again.world("sb")[..2], moved[..2]);

    // undo, then move again and reset
    r.app_mut().undo_layout();
    r.settle();
    assert_eq!(r.world("sb")[..2], auto[..2]);
    assert!(!layout.exists());
    let at = r.app().id_screen_rect(id).unwrap();
    let grab = pos2(at.center().x, at.top() + 6.0);
    r.drag(grab, grab + vec2(0.0, 120.0));
    assert!(r.app().is_arranged());
    r.click("Reset layout");
    assert!(!r.app().is_arranged());
    assert_eq!(r.world("sb")[..2], auto[..2]);
}

#[test]
fn no_testbench_without_uvm() {
    if SlangRunner::locate().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let sv = dir.path().join("m.sv");
    std::fs::write(&sv, "module c; endmodule\nmodule m; c u(); endmodule\n").unwrap();
    let out = build_design(
        &SlangConfig {
            files: vec![sv],
            top: Some("m".into()),
            ..Default::default()
        },
        &dir.path().join("db"),
    )
    .unwrap();
    let mut r = rig(Session::default(), None);
    r.attach(&out.index_path);
    assert!(!r.app().has_testbench());
    assert!(!r.label("Testbench"));
    assert!(r.app().tb_overlay_status().is_none());
    r.app_mut().show_testbench();
    r.settle();
    assert!(!r.app().testbench_shown());
    assert_eq!(r.fake().boxes, vec!["u".to_owned()]);
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut().dispatch(Action::SetSearchQuery("u".into()));
    r.settle();
    assert!(
        r.app()
            .state
            .search
            .results
            .iter()
            .all(|e| e.component.is_none())
    );
}
