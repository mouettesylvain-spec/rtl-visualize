//! egui_kittest interaction tests (headless). Slang-backed tests skip without slang.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use proptest::prelude::*;
use rtlv_app::app::App;
use rtlv_app::canvas::{CanvasEvent, FakeCanvas, FakeState};
use rtlv_app::pipeline::{Source, failure_from};
use rtlv_app::state::{Action, BuildState, NodePath, Session, ThemePref};
use rtlv_db::Design;
use rtlv_frontend::{FrontendError, SlangConfig, SlangRunner, build_design};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

struct Built {
    _dir: tempfile::TempDir,
    index: PathBuf,
}

fn build(files: &[&str], top: &str) -> Option<Built> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(
        &SlangConfig {
            files: files.iter().map(|f| fixtures().join(f)).collect(),
            top: Some(top.into()),
            ..Default::default()
        },
        dir.path(),
    )
    .expect("build_design");
    Some(Built {
        index: out.index_path,
        _dir: dir,
    })
}

fn mini_riscv() -> Option<Built> {
    let mut v: Vec<String> = std::fs::read_dir(fixtures().join("mini_riscv"))
        .unwrap()
        .map(|e| format!("mini_riscv/{}", e.unwrap().file_name().to_string_lossy()))
        .filter(|n| n.ends_with(".sv"))
        .collect();
    v.sort();
    let refs: Vec<&str> = v.iter().map(String::as_str).collect();
    build(&refs, "rv_top")
}

struct Rig {
    h: Harness<'static, App>,
    fake: Arc<Mutex<FakeState>>,
}

fn rig(session_path: Option<PathBuf>) -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    let app = App::new(Box::new(canvas), Session::default(), session_path);
    let h = Harness::builder()
        .with_size(vec2(1300.0, 800.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    Rig { h, fake }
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
}

#[test]
fn click_tree_row_selects_and_info_shows_params_and_source() {
    let Some(b) = build(&["hier.sv"], "top") else {
        return;
    };
    let mut r = rig(None);
    r.attach(&b.index);
    // root row + children listing
    assert!(r.h.query_all_by_label("top").count() >= 1);
    r.h.get_by_label("u_mid").click();
    r.settle();
    let sel = r.app().state.selection().cloned().expect("selected");
    assert_eq!(sel.len(), 1);
    assert!(
        r.app().state.focus().is_empty(),
        "same parent: focus unchanged"
    );
    // info panel: header (tree row + info header), source location with line, resolved
    // parameters with override marker
    assert!(r.h.query_all_by_label("u_mid").count() >= 2);
    r.h.get_by_label_contains("hier.sv:");
    r.h.get_by_label("N");
    r.h.get_by_label("W");
    r.h.get_by_label("16");
    assert!(
        r.h.query_all_by_label("override").count() >= 2,
        "overridden params are marked"
    );
    r.h.get_by_label_contains("children: 3");
    // camera flew to the box and the canvas highlights it
    assert_eq!(r.fake.lock().unwrap().flies.len(), 1);
    assert!(r.fake.lock().unwrap().selection.is_some());
    // copy button
    r.h.get_by_label("Copy source location").click();
    r.settle();
    let copied = r.app().last_copied.clone().expect("copied");
    assert!(copied.contains("hier.sv:"), "{copied}");
}

#[test]
fn dive_up_breadcrumb_via_ui() {
    let Some(b) = build(&["hier.sv"], "top") else {
        return;
    };
    let mut r = rig(None);
    r.attach(&b.index);
    r.h.get_by_label("u_mid").click();
    r.settle();
    r.h.get_by_label("Dive").click();
    r.settle();
    assert_eq!(r.app().state.focus().len(), 1);
    assert_eq!(r.fake.lock().unwrap().scenes, 2, "new scene shown");
    // breadcrumb shows the path; clicking the root crumb goes back
    r.h.get_by_label("breadcrumb top").click();
    r.settle();
    assert!(r.app().state.focus().is_empty());
    // Backspace goes up from a dive
    r.h.get_by_label("u_mid").click();
    r.settle();
    r.h.get_by_label("Dive").click();
    r.settle();
    r.h.press_key(Key::Backspace);
    r.settle();
    assert!(r.app().state.focus().is_empty());
    assert_eq!(r.app().state.selection().map(|s| s.len()), Some(1));
}

#[test]
fn canvas_events_select_and_dive() {
    let Some(b) = build(&["hier.sv"], "top") else {
        return;
    };
    let mut r = rig(None);
    r.attach(&b.index);
    let (fp, sc) = r.app().current_scene().cloned().expect("scene");
    assert!(fp.is_empty());
    let boxes = rtlv_app::canvas::child_boxes(&sc);
    let (id, _) = boxes.iter().find(|b| b.1 == "u_mid").cloned().unwrap();
    r.fake.lock().unwrap().queued.push(CanvasEvent::Click(id));
    r.settle();
    assert_eq!(r.app().state.selection().map(|s| s.len()), Some(1));
    r.fake
        .lock()
        .unwrap()
        .queued
        .push(CanvasEvent::DoubleClick(id));
    r.settle();
    assert_eq!(r.app().state.focus().len(), 1);
}

#[test]
fn theme_switch_changes_visuals_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let sp = dir.path().join("session.json");
    let mut r = rig(Some(sp.clone()));
    r.h.run_steps(2);
    r.h.get_by_label("View").click();
    r.h.run_steps(2);
    r.h.get_by_label("Dark").click();
    r.h.run_steps(3);
    let dark = r.h.ctx.style().visuals.clone();
    assert!(dark.dark_mode);
    assert_eq!(r.fake.lock().unwrap().dark, Some(true));
    if r.h.query_by_label("Light").is_none() {
        r.h.get_by_label("View").click();
        r.h.run_steps(2);
    }
    r.h.get_by_label("Light").click();
    r.h.run_steps(3);
    let light = r.h.ctx.style().visuals.clone();
    assert!(!light.dark_mode);
    assert_ne!(dark.panel_fill, light.panel_fill);
    assert_eq!(r.fake.lock().unwrap().dark, Some(false));
    let (s, w) = Session::load(&sp);
    assert!(w.is_none());
    assert_eq!(s.theme, ThemePref::Light);
}

#[test]
fn ctrl_k_search_and_enter_jumps() {
    let Some(b) = mini_riscv() else { return };
    let mut r = rig(None);
    r.attach(&b.index);
    r.h.press_key_modifiers(Modifiers::CTRL, Key::K);
    r.h.run_steps(2);
    assert!(r.app().state.search.open);
    r.h.input_mut().events.push(egui::Event::Text("alu".into()));
    r.settle();
    assert!(
        !r.app().state.search.results.is_empty(),
        "results for `alu`: {:?}",
        r.app().state.search
    );
    let first = r.app().state.search.results[0].clone();
    r.h.press_key(Key::Enter);
    r.settle();
    assert!(!r.app().state.search.open);
    if first.select {
        assert_eq!(r.app().state.selection(), Some(&first.path));
        assert_eq!(
            r.app().state.focus()[..],
            first.path[..first.path.len() - 1]
        );
    } else {
        assert_eq!(r.app().state.focus(), &first.path);
    }
    // Escape closes without jumping
    r.h.press_key_modifiers(Modifiers::CTRL, Key::K);
    r.h.run_steps(2);
    assert!(r.app().state.search.open);
    r.h.press_key(Key::Escape);
    r.h.run_steps(2);
    assert!(!r.app().state.search.open);
}

#[test]
fn error_panel_shows_slang_diagnostics() {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut r = rig(None);
    let ctx = r.h.ctx.clone();
    r.h.state_mut().start(
        &ctx,
        Source::Sv {
            files: vec![fixtures().join("errors/syntax_bad_token.sv")],
            filelists: vec![],
            incdirs: vec![],
            defines: vec![],
            top: "bad".into(),
            cache: dir.path().to_owned(),
        },
    );
    let t = std::time::Instant::now();
    while !matches!(r.app().state.build, BuildState::Failed { .. }) {
        assert!(t.elapsed() < Duration::from_secs(60), "build never failed");
        std::thread::sleep(Duration::from_millis(20));
        r.h.run_steps(1);
    }
    r.h.run_steps(2);
    r.h.get_by_label("Build failed");
    let BuildState::Failed { diags, .. } = &r.app().state.build else {
        unreachable!()
    };
    assert!(!diags.is_empty(), "diagnostics expected");
    assert!(
        r.h.query_all_by_label_contains("syntax_bad_token.sv")
            .count()
            >= 1
    );
}

#[test]
fn no_slang_shows_actionable_message() {
    let mut r = rig(None);
    r.h.run_steps(1);
    let e = FrontendError::SlangNotFound {
        tried: vec!["/nonexistent/slang".into()],
    };
    r.h.state_mut().handle_build_msg(failure_from(&e));
    r.h.run_steps(2);
    r.h.get_by_label("Build failed");
    r.h.get_by_label_contains("slang was not found");
    r.h.get_by_label_contains("RTLV_SLANG");
}

#[test]
fn bad_design_path_reports_error() {
    let r = rig(None);
    let mut app = r;
    let dir = tempfile::tempdir().unwrap();
    let msg = rtlv_app::pipeline::run_source(&Source::Design(dir.path().to_owned()), &|_| {});
    app.h.state_mut().handle_build_msg(msg);
    app.h.run_steps(2);
    app.h.get_by_label("Build failed");
}

#[test]
fn filter_narrows_loaded_rows_and_expand_arrow_toggles() {
    let Some(b) = mini_riscv() else { return };
    let mut r = rig(None);
    r.attach(&b.index);
    let kids = match r.app().cached_children(&NodePath::new()) {
        Some(Ok(k)) => k.clone(),
        o => panic!("root children not loaded: {o:?}"),
    };
    assert!(kids.len() >= 2);
    for k in &kids {
        r.h.get_by_label(k.name.as_str());
    }
    let (keep, hide) = (&kids[0].name, &kids[1].name);
    r.h.state_mut().dispatch(Action::SetFilter(keep.clone()));
    r.h.run_steps(2);
    r.h.get_by_label(keep.as_str());
    assert!(r.h.query_by_label(hide.as_str()).is_none());
    r.h.state_mut().dispatch(Action::SetFilter(String::new()));
    r.h.run_steps(2);
    // expand the first child through its arrow (the root row has no arrow: always open)
    r.h.get_by_label(format!("toggle {keep}").as_str()).click();
    r.settle();
    assert!(r.app().state.is_expanded(&vec![kids[0].inst]));
    assert!(r.app().cached_children(&vec![kids[0].inst]).is_some());
}

fn known_paths(app: &App) -> Vec<NodePath> {
    fn walk(app: &App, p: &NodePath, out: &mut Vec<NodePath>) {
        out.push(p.clone());
        if let Some(Ok(rows)) = app.cached_children(p) {
            for r in rows.iter().filter(|r| r.resolved) {
                let mut c = p.clone();
                c.push(r.inst);
                walk(app, &c, out);
            }
        }
    }
    let mut v = Vec::new();
    walk(app, &NodePath::new(), &mut v);
    v
}

fn lazy_case(index: &Path, picks: &[usize]) {
    let mut r = rig(None);
    r.attach(index);
    let design: Arc<Design> = r.app().design().unwrap().clone();
    let root_kids = match r.app().cached_children(&NodePath::new()) {
        Some(Ok(k)) => k.len(),
        _ => 0,
    };
    // baseline: root + the direct children the focus scene needed
    let base = design.load_count();
    assert!(base <= 1 + root_kids, "baseline {base} > 1 + {root_kids}");
    // loads are cumulative: collapsing a node again does not unload it
    let mut ever = std::collections::BTreeSet::new();
    for &pick in picks {
        let paths = known_paths(r.app());
        let p = paths[pick % paths.len()].clone();
        r.h.state_mut().dispatch(Action::ToggleExpand(p));
        r.settle();
        ever.extend(r.app().state.session.expanded.iter().cloned());
        let expanded = ever.len();
        assert!(
            design.load_count() <= 1 + root_kids + expanded,
            "loaded {} modules with only {expanded} ever expanded (+root +{root_kids} children)",
            design.load_count()
        );
    }
}

#[test]
fn lazy_expansion_fixed_sequence() {
    let Some(b) = mini_riscv() else { return };
    lazy_case(&b.index, &[0, 1, 2, 3, 1, 4, 2]);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 8, .. ProptestConfig::default() })]
    #[test]
    fn lazy_expansion_never_loads_more_than_expanded(picks in proptest::collection::vec(0usize..64, 1..10)) {
        if let Some(b) = shared_mini() {
            lazy_case(b, &picks);
        }
    }
}

fn shared_mini() -> Option<&'static PathBuf> {
    static CELL: std::sync::OnceLock<Option<Built>> = std::sync::OnceLock::new();
    CELL.get_or_init(mini_riscv).as_ref().map(|b| &b.index)
}
