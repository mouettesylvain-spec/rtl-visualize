//! T41: T37 review fixes in the testbench view (ADR-0013 "Amended after T37"): the testbench
//! issues tab (click goes to the component, else the source), concrete tests only in the
//! picker, info panel texts (no empty "Condition", overlay status on its own, wrapped lines,
//! condition texts as they are), the RTL list of bound components under an overlay, reveal
//! framing the whole scene when readable, and the natural order of children and search hits.
//! Real slang + UVM 1.2 on `tests/fixtures/uvm_adv`, `uvm_apb` and an inline testbench. Skips
//! without slang or `RTLV_UVM_HOME`. Never touches the user's config.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::{FakeCanvas, FakeState, RenderCanvas};
use rtlv_app::state::{Action, Session};
use rtlv_db::Design;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};

const ADV: [&str; 4] = ["adv_if.sv", "adv_dut.sv", "adv_pkg.sv", "adv_tb_top.sv"];
const APB: [&str; 4] = ["apb_if.sv", "apb_slave.sv", "apb_pkg.sv", "tb_top.sv"];
const ENV: &str = "uvm_test_top.env";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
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

/// `files` (name, text) written to a temporary directory and built with UVM.
fn build_files(files: &[(&str, String)], top: &str) -> Option<Built> {
    let uvm = uvm_home()?;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    for (n, text) in files {
        std::fs::write(src.join(n), text).unwrap();
    }
    let out = build_design(
        &SlangConfig {
            files: files.iter().map(|(n, _)| src.join(n)).collect(),
            top: Some(top.into()),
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

fn build_fixture(name: &str, files: &[&str], top: &str) -> Option<Built> {
    let f = fixtures().join(name);
    let files: Vec<(&str, String)> = files
        .iter()
        .map(|n| (*n, std::fs::read_to_string(f.join(n)).unwrap()))
        .collect();
    build_files(&files, top)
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

fn rig(session: Session) -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    Rig {
        h: harness(App::new(Box::new(canvas), session, None)),
        fake: Some(fake),
    }
}

fn gpu_rig() -> Rig {
    let app = App::new(Box::new(RenderCanvas::headless()), Session::default(), None);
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
    fn has(&self, l: &str) -> bool {
        self.h.query_by_label(l).is_some()
    }
    fn has_part(&self, l: &str) -> bool {
        self.h.query_by_label_contains(l).is_some()
    }
    fn click(&mut self, l: &str) {
        self.h.get_by_label(l).click();
        self.settle();
    }
    /// Top of the widget with this label (accessibility bounds).
    fn top(&self, l: &str) -> f64 {
        self.h.get_by_label(l).bounding_box().unwrap().y0
    }
}

#[test]
fn issues_tab_lists_testbench_issues_and_goes_to_them() {
    let Some(b) = build_fixture("uvm_adv", &ADV, "adv_tb_top") else {
        return;
    };
    let mut r = rig(Session::default());
    r.attach(&b.index);
    r.app_mut().show_testbench();
    r.settle();
    let n = r.app().tb_tree().unwrap().issues.len();
    assert!(n >= 3, "{:?}", r.app().tb_tree().unwrap().issues);
    r.click(&format!("Issues ({n})"));
    for l in [
        "testbench issue: config_db get `vif` has no matching set in env.lanes[*]",
        "testbench issue: connection: lanes[i][j].mon.ap.connect(sb.err_fifo.analysis_export) \
         in env",
        "open testbench issue at adv_pkg.sv:89",
    ] {
        assert!(r.has(l), "{l}");
    }
    // a click goes to the component
    r.click("testbench issue: config_db get `vif` has no matching set in env.lanes[*]");
    assert_eq!(r.app().tb_focus(), ENV);
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.lanes[*]"));
    assert!(r.app().testbench_shown());
    // back to the component info
    r.click("Component");
    assert!(r.has("class adv_agent"));
}

#[test]
fn a_testbench_level_issue_opens_its_source() {
    let Some(b) = build_files(&[("tb.sv", DIAG_TB.to_owned())], "d_top") else {
        return;
    };
    let mut r = rig(Session::default());
    // an editor that cannot run: the location is copied, nothing is launched
    let cfg = b.dir.path().join("editor.toml");
    std::fs::write(
        &cfg,
        "editor = \"custom\"\ncustom = [\"/no/such/editor\", \"{file}\"]\n",
    )
    .unwrap();
    r.app_mut().set_editor_config(Some(cfg));
    r.attach(&b.index);
    r.app_mut().show_testbench();
    r.settle();
    let issues = &r.app().tb_tree().unwrap().issues;
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].component, "");
    r.click("Issues (1)");
    let row = "testbench issue: component created with a parent other than `this`; not shown: \
               stray = d_drv::type_id::create(\"stray\", agt_1) in testbench";
    assert!(r.has(row));
    assert!(r.has("open testbench issue at tb.sv:21"));
    r.click(row);
    let t0 = Instant::now();
    while r.app().last_copied.is_none() {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "{:?}",
            r.app().notice
        );
        std::thread::sleep(Duration::from_millis(20));
        r.h.step();
    }
    let c = r.app().last_copied.clone().unwrap();
    assert!(c.contains("tb.sv:21"), "{c}");
}

#[test]
fn test_picker_lists_concrete_tests_and_skips_an_abstract_session_test() {
    let Some(b) = build_fixture("uvm_adv", &ADV, "adv_tb_top") else {
        return;
    };
    let session = Session {
        uvm_test: Some("adv_base_test".into()),
        ..Default::default()
    };
    let mut r = rig(session);
    r.attach(&b.index);
    assert_eq!(
        r.app().tb_tests(),
        vec!["adv_inst_test".to_owned(), "adv_test".to_owned()]
    );
    assert!(
        r.has_part("Testbench: adv_inst_test"),
        "default per ADR-0013"
    );
    r.click("test picker");
    assert!(r.has("test adv_test"));
    assert!(
        !r.has("test adv_base_test"),
        "abstract tests are not listed"
    );
}

#[test]
fn info_panel_texts_conditions_overlay_and_wrapping() {
    let Some(b) = build_fixture("uvm_adv", &ADV, "adv_tb_top") else {
        return;
    };
    let mut r = rig(Session::default());
    r.attach(&b.index);
    r.app_mut().set_uvm_test(Some("adv_test".into()));
    r.app_mut()
        .set_uvm_topology(Some(fixtures().join("uvm_adv/topology_adv_test.json")));
    r.settle();
    // a certain, confirmed component: the overlay status alone, no "Condition"
    r.app_mut().tb_reveal(&format!("{ENV}.sb"));
    r.settle();
    assert!(r.has("simulator run: created in the simulated run"));
    assert!(
        !r.has("Condition"),
        "no condition section without a condition"
    );
    assert!(!r.has_part("confirmed by the simulator run"));
    // a conditional one: the text as it is, no "only if only if"
    r.app_mut().tb_reveal(&format!("{ENV}.sub_in.agt.drv"));
    r.settle();
    assert!(r.has("Condition"));
    assert!(r.has("condition: only if cfg.is_active == UVM_ACTIVE"));
    assert!(!r.has_part("only if only if"));
    // long connection lines wrap inside the panel
    r.app_mut().tb_reveal(&format!("{ENV}.sb.err_fifo"));
    r.settle();
    let wide = 1400.0;
    let buttons: Vec<_> =
        r.h.query_all_by_label_contains("go to uvm_test_top.env.lane_")
            .map(|n| n.bounding_box().unwrap())
            .collect();
    assert!(!buttons.is_empty());
    for bb in &buttons {
        assert!(bb.x1 <= wide - 4.0, "clipped at the panel edge: {bb:?}");
    }
    assert!(
        buttons.iter().any(|bb| bb.y1 - bb.y0 > 26.0),
        "the long lines take two lines: {buttons:?}"
    );
}

#[test]
fn rtl_list_marks_components_not_created_in_the_run() {
    let Some(b) = build_fixture("uvm_apb", &APB, "tb_top") else {
        return;
    };
    let mut r = rig(Session::default());
    r.attach(&b.index);
    r.app_mut()
        .set_uvm_topology(Some(fixtures().join("uvm_apb/topology_mismatch.json")));
    r.settle();
    r.app_mut().show_rtl_instance("tb_top.bus");
    r.settle();
    assert!(!r.app().testbench_shown());
    assert!(
        r.has("show component uvm_test_top.env.slave_1.drv (not created in the simulated run)")
    );
    assert!(r.has("show component uvm_test_top.env.master.drv"));
    assert!(r.has("show component uvm_test_top.env.slave_1.mon"));
    // the marked one still goes there
    r.click("show component uvm_test_top.env.slave_1.drv (not created in the simulated run)");
    assert_eq!(r.app().tb_selection(), Some("uvm_test_top.env.slave_1.drv"));
}

#[test]
fn reveal_frames_the_component_instead_of_flying_close() {
    let Some(b) = build_fixture("uvm_apb", &APB, "tb_top") else {
        return;
    };
    // what is asked of the canvas
    let mut r = rig(Session::default());
    r.attach(&b.index);
    r.app_mut().tb_reveal(&format!("{ENV}.sb"));
    r.settle();
    {
        let f = r.fake();
        assert!(f.flies.is_empty(), "no close-up fly");
        assert_eq!(f.reveals.len(), 1);
    }
    // the real camera: the whole (readable) scene of env, not a close-up of sb
    let mut g = gpu_rig();
    g.attach(&b.index);
    g.app_mut().show_testbench();
    g.settle();
    g.app_mut().tb_dive(&format!("{ENV}.master"));
    g.settle();
    g.app_mut().tb_reveal(&format!("{ENV}.sb"));
    g.settle();
    let t0 = Instant::now();
    while g.app().view_info().is_none_or(|v| v.animating) {
        assert!(t0.elapsed() < Duration::from_secs(10));
        g.h.step();
    }
    assert_eq!(g.app().tb_focus(), ENV);
    whole_scene_in_view(&g);
    // again, the scene on screen already: same framing
    g.app_mut().tb_reveal(&format!("{ENV}.master"));
    g.settle();
    let t0 = Instant::now();
    while g.app().view_info().is_none_or(|v| v.animating) {
        assert!(t0.elapsed() < Duration::from_secs(10));
        g.h.step();
    }
    whole_scene_in_view(&g);
}

/// The focus scene is shown whole (centred, at most the fit zoom): no cropped title.
fn whole_scene_in_view(g: &Rig) {
    let v = g.app().view_info().unwrap();
    let rs = &g.app().tb_scene().unwrap().render_scene;
    let r = rs.modules[rs.root()].rect;
    let centre = [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5];
    assert!(v.zoom <= v.fit_zoom * 1.02, "the scene fits: {v:?} {r:?}");
    for k in 0..2 {
        assert!(
            (v.target[k] - centre[k]).abs() <= 0.02 * r[2 + k],
            "centred on the scene, not on the box: {v:?} {r:?}"
        );
    }
}

#[test]
fn children_and_search_hits_in_natural_order() {
    let Some(b) = build_files(&[("tb.sv", DIAG_TB.to_owned())], "d_top") else {
        return;
    };
    let mut r = rig(Session::default());
    r.attach(&b.index);
    r.app_mut().tb_reveal(&format!("{ENV}.agt_1"));
    r.settle();
    let (a1, a2, a10) = (
        r.top("component agt_1"),
        r.top("component agt_2"),
        r.top("component agt_10"),
    );
    assert!(a1 < a2 && a2 < a10, "{a1} {a2} {a10}");
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut().dispatch(Action::SetSearchQuery("agt".into()));
    r.settle();
    let comps: Vec<String> = r
        .app()
        .state
        .search
        .results
        .iter()
        .filter_map(|e| e.component.clone())
        .collect();
    assert_eq!(
        comps,
        [
            "uvm_test_top.env.agt_1",
            "uvm_test_top.env.agt_2",
            "uvm_test_top.env.agt_10"
        ]
    );
}

/// Children whose names need a natural sort, an abstract base test and a component created
/// with another parent (a TbDb diagnostic without a component, line 21).
const DIAG_TB: &str = r#"`include "uvm_macros.svh"
package d_pkg;
  import uvm_pkg::*;
  class d_drv extends uvm_driver;
    `uvm_component_utils(d_drv)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class d_agent extends uvm_agent;
    `uvm_component_utils(d_agent)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class d_env extends uvm_env;
    `uvm_component_utils(d_env)
    d_agent agt_2, agt_10, agt_1;
    d_drv stray;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      agt_10 = d_agent::type_id::create("agt_10", this);
      agt_2 = d_agent::type_id::create("agt_2", this);
      agt_1 = d_agent::type_id::create("agt_1", this);
      stray = d_drv::type_id::create("stray", agt_1);
    endfunction
  endclass
  virtual class d_base_test extends uvm_test;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class d_test extends d_base_test;
    `uvm_component_utils(d_test)
    d_env env;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      env = d_env::type_id::create("env", this);
    endfunction
  endclass
endpackage
module d_top;
  import uvm_pkg::*;
  initial run_test();
endmodule
"#;
