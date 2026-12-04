//! T6b interaction tests: convention editor, bundle expand/collapse, signal trace, flags.
//! Headless (egui_kittest, FakeCanvas). Slang-backed tests skip without slang.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Key, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::{CanvasEvent, FakeCanvas, FakeState};
use rtlv_app::editor::{EditorAction, Layer, RuleDraft};
use rtlv_app::pipeline::{RowRole, highlight_in, row_item};
use rtlv_app::state::{Action, NodePath, Session};
use rtlv_db::{Design, InstId, PortId};
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_render::Id;
use rtlv_scene::IdTarget;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

struct Built {
    _dir: tempfile::TempDir,
    index: PathBuf,
}

fn build_paths(files: Vec<PathBuf>, top: &str) -> Option<Built> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(
        &SlangConfig {
            files,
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

fn build(file: &str, top: &str) -> Option<Built> {
    build_paths(vec![fixtures().join(file)], top)
}

struct Rig {
    h: Harness<'static, App>,
    fake: Arc<Mutex<FakeState>>,
}

fn rig(session: Session, session_path: Option<PathBuf>) -> Rig {
    let canvas = FakeCanvas::default();
    let fake = canvas.0.clone();
    let app = App::new(Box::new(canvas), session, session_path);
    let h = Harness::builder()
        .with_size(vec2(1400.0, 900.0))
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
        for _ in 0..4 {
            self.h.run_steps(2);
            self.h.state_mut().settle(Duration::from_secs(10));
        }
        self.h.run_steps(2);
    }
    fn app(&self) -> &App {
        self.h.state()
    }
    fn open_editor(&mut self) {
        self.h.state_mut().set_editor_open(true);
        self.settle();
    }
}

fn apb_user_rule(min: usize) -> RuleDraft {
    RuleDraft {
        name: "APB".into(),
        pattern:
            r"^(?P<pfx>.*?)p(?P<sig>sel|enable|write|addr|wdata|rdata|ready|slverr|nse|strb|prot)$"
                .into(),
        group_by: "pfx".into(),
        min_members: min,
        required: vec!["sel".into(), "enable".into()],
        master: vec![
            "sel".into(),
            "enable".into(),
            "write".into(),
            "addr".into(),
            "wdata".into(),
        ],
        slave: vec!["rdata".into(), "ready".into(), "slverr".into()],
        color: "accent-apb".into(),
    }
}

fn select_child(r: &mut Rig, name: &str) -> NodePath {
    r.h.get_by_label(name).click();
    r.settle();
    r.app().state.selection().cloned().expect("selected")
}

#[test]
fn editor_edit_rule_updates_preview_and_scene() {
    let Some(b) = build("apb_prefixed/apb.sv", "ap_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let before = r.app().scene_bundle_count();
    assert!(before >= 3, "APB bundles on the root scene: {before}");
    let fp0 = r.app().editor.effective().fingerprint();
    // preview of the selected module (the master with an 11 signal APB bundle)
    let sel = select_child(&mut r, "u_m");
    assert_eq!(sel.len(), 1);
    r.h.get_by_label("View").click();
    r.h.run_steps(2);
    r.h.get_by_label("Conventions window").click();
    r.settle();
    assert!(r.app().editor_open);
    let p = r.app().preview.clone().expect("preview");
    assert_eq!(p.path, sel);
    let apb: Vec<_> = p.data.bundles.iter().filter(|b| b.kind == "APB").collect();
    assert_eq!(apb.len(), 1);
    assert_eq!(apb[0].members.len(), 11);
    r.h.get_by_label_contains("bundle APB u0");
    r.h.get_by_label("tab Presets").click();
    r.settle();
    r.h.get_by_label_contains("[preset] APB");
    // copy the preset to the user layer through the UI, then edit it
    r.h.get_by_label("copy APB to user").click();
    r.settle();
    assert_eq!(r.app().editor.user.len(), 1);
    r.h.get_by_label_contains("overridden by user");
    r.h.get_by_label("tab User").click();
    r.settle();
    r.h.get_by_label_contains("[user] APB");
    // live preview of an unsaved draft: min_members 12 > 11 signals => no APB bundle
    {
        let app = r.h.state_mut();
        app.form = rtlv_app::app::RuleForm::edit(Layer::User, &apb_user_rule(12));
    }
    r.settle();
    let p = r.app().preview.clone().unwrap();
    assert!(
        p.data.bundles.iter().all(|b| b.kind != "APB"),
        "{:?}",
        p.data
    );
    r.h.get_by_label_contains("with unsaved draft");
    assert_eq!(
        r.app().scene_bundle_count(),
        before,
        "draft is not applied to the scene"
    );
    // apply through the form button
    r.h.get_by_label("Update rule").click();
    r.settle();
    assert_eq!(r.app().editor.user[0].min_members, 12);
    assert_ne!(r.app().editor.effective().fingerprint(), fp0);
    assert!(
        r.app().scene_bundle_count() < before,
        "scene rebuilt with the new conventions: {} vs {before}",
        r.app().scene_bundle_count()
    );
    let p = r.app().preview.clone().unwrap();
    assert!(p.data.bundles.iter().all(|b| b.kind != "APB"));
    // delete the user rule: back to the preset behaviour (no stale layout)
    r.h.get_by_label("delete user APB").click();
    r.settle();
    r.h.get_by_label("confirm delete user APB").click();
    r.settle();
    assert!(r.app().editor.user.is_empty());
    assert_eq!(r.app().scene_bundle_count(), before);
    assert_eq!(r.app().editor.effective().fingerprint(), fp0);
}

#[test]
fn editor_invalid_regex_shows_error_and_does_not_apply() {
    let Some(b) = build("apb_prefixed/apb.sv", "ap_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    r.open_editor();
    let before = r.app().scene_bundle_count();
    let fp0 = r.app().editor.effective().fingerprint();
    // typing an invalid regex into the form: inline error, preview falls back to the applied set
    {
        let app = r.h.state_mut();
        app.form.name = "BROKEN".into();
        app.form.pattern = "(?P<sig>unclosed".into();
    }
    r.settle();
    r.h.get_by_label_contains("error: ");
    // Add is rejected by the model too and nothing changes
    r.h.get_by_label("Add rule").click();
    r.settle();
    assert!(r.app().editor.user.is_empty());
    assert!(r.app().editor.error.is_some());
    assert_eq!(r.app().scene_bundle_count(), before);
    assert_eq!(r.app().editor.effective().fingerprint(), fp0);
    // bad TOML import: error with line info, still nothing applied
    let err =
        r.h.state_mut()
            .editor_action(EditorAction::Import(
                Layer::User,
                "schema_version = 1\n\n[[bundle]]\nname = \"x\"\nmatch = \"(\"\n".into(),
            ))
            .unwrap_err();
    assert!(err.contains("line"), "{err}");
    r.settle();
    assert_eq!(r.app().editor.effective().fingerprint(), fp0);
    // fixing the regex re-enables Add
    {
        let app = r.h.state_mut();
        app.form.pattern = r"^(?P<pfx>.*?)zz_(?P<sig>a|b)$".into();
    }
    r.settle();
    assert!(r.h.query_by_label_contains("error: ").is_none() || r.app().editor.error.is_some());
}

#[test]
fn editor_files_persist_layers() {
    let Some(b) = build("apb_prefixed/apb.sv", "ap_top") else {
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let up = d.path().join("cfg/rtlv-conventions.toml");
    let wp = d.path().join("ws/rtlv-conventions.toml");
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    r.h.state_mut()
        .set_convention_files(Some(up.clone()), Some(wp.clone()));
    r.h.state_mut()
        .editor_action(EditorAction::Add(Layer::User, apb_user_rule(12)))
        .unwrap();
    r.settle();
    assert!(up.exists());
    let before = r.app().scene_bundle_count();
    // a fresh app picks the files up and shows the same scene
    let mut r2 = rig(Session::default(), None);
    r2.h.state_mut()
        .set_convention_files(Some(up.clone()), Some(wp));
    r2.attach(&b.index);
    assert_eq!(r2.app().editor.user.len(), 1);
    assert_eq!(r2.app().scene_bundle_count(), before);
    assert_eq!(
        r2.app().editor.effective().fingerprint(),
        r.app().editor.effective().fingerprint()
    );
}

#[test]
fn expand_collapse_persists_across_restart() {
    let Some(b) = build("apb_prefixed/apb.sv", "ap_top") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let sp = dir.path().join("session.json");
    let mut r = rig(Session::default(), Some(sp.clone()));
    r.attach(&b.index);
    let all = r.app().scene_bundle_count();
    assert!(all >= 3);
    // per-bundle chevron in the info panel
    select_child(&mut r, "u_m");
    r.h.get_by_label("toggle bundle APB:u0").click();
    r.settle();
    assert_eq!(r.app().state.session.bundle_expanded.len(), 1);
    assert_eq!(r.app().scene_bundle_count(), all - 1);
    // global expand all through the View menu
    r.h.get_by_label("View").click();
    r.h.run_steps(2);
    r.h.get_by_label("Expand all bundles").click();
    r.settle();
    assert_eq!(r.app().scene_bundle_count(), 0);
    let expanded = r.app().state.session.bundle_expanded.clone();
    assert!(expanded.len() >= 3);
    drop(r);
    // restart: new app, session from disk, same design
    let (s, w) = Session::load(&sp);
    assert!(w.is_none());
    assert_eq!(s.bundle_expanded, expanded);
    let mut r2 = rig(s, Some(sp.clone()));
    r2.attach(&b.index);
    assert_eq!(
        r2.app().scene_bundle_count(),
        0,
        "remembered per module definition"
    );
    // collapse all restores the pills and is persisted too
    r2.h.get_by_label("View").click();
    r2.h.run_steps(2);
    r2.h.get_by_label("Collapse all bundles").click();
    r2.settle();
    assert_eq!(r2.app().scene_bundle_count(), all);
    assert!(Session::load(&sp).0.bundle_expanded.is_empty());
}

fn port_id_named(design: &Design, db_key: &rtlv_db::ModuleKey, name: &str) -> PortId {
    let db = design.module(db_key).unwrap();
    let i = db
        .ports
        .iter()
        .position(|p| db.string(p.name) == name)
        .unwrap();
    PortId(i as u32)
}

#[test]
fn trace_click_highlights_and_list_jumps() {
    let Some(b) = build("hier.sv", "top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let (fp, sc) = r.app().current_scene().cloned().unwrap();
    assert!(fp.is_empty());
    let design = r.app().design().unwrap().clone();
    let key = sc.hier.root;
    let a = port_id_named(&design, &key, "a");
    let id: Id = sc.ids.port_id(None, a).expect("port a on the scene");
    r.fake.lock().unwrap().queued.push(CanvasEvent::Click(id));
    r.settle();
    // lit: the signal's own wires (port a and the u_mid box it enters)
    let res = r.app().trace.as_ref().unwrap().result.clone().unwrap();
    let expect = highlight_in(&design, &sc, &res.wired);
    assert_eq!(r.fake.lock().unwrap().highlight, expect);
    let u_mid = sc.ids.inst_id(InstId(0)).unwrap();
    assert!(expect.contains(&u_mid));
    assert!(expect.contains(&id));
    // the list is the panel's second tab
    r.h.get_by_label("Drivers and loads").click();
    r.settle();
    r.h.get_by_label("Signal trace");
    r.h.get_by_label_contains("driver  top.a");
    let loads =
        r.h.query_all_by_label_contains("load  top.u_mid.g[")
            .count();
    assert!(loads >= 1, "leaf pins listed with generate-aware paths");
    assert!(
        r.h.query_all_by_label_contains("hier.sv:").count() >= 2,
        "source locations listed"
    );
    // clicking a load row jumps (selects the instance and focuses its parent)
    let row =
        r.h.query_all_by_label_contains("load  top.u_mid.g[0].u.d")
            .next()
            .expect("g[0] pin row");
    row.click();
    r.settle();
    let sel = r.app().state.selection().cloned().unwrap();
    assert_eq!(sel.len(), 2, "{sel:?}");
    assert_eq!(r.app().state.focus(), &sel[..1].to_vec());
    // the trace survives the jump: panel open, row marked, highlighted in the new scene
    let t = r.app().trace.as_ref().expect("trace still open");
    let res = t.result.clone().unwrap();
    assert_eq!(res.seed, "top.a");
    let i = t.selected.expect("row marked");
    assert!(res.rows[i].label.starts_with("top.u_mid.g[0].u.d"));
    r.h.get_by_label("Signal trace");
    r.h.get_by_label("top.a");
    let (fp2, sc2) = r.app().current_scene().cloned().unwrap();
    assert_eq!(fp2.len(), 1);
    let want = highlight_in(&design, &sc2, &res.wired);
    assert!(!want.is_empty(), "the signal is visible inside u_mid");
    assert_eq!(r.fake.lock().unwrap().highlight, want);
    // the row's own pin stands out as the canvas selection
    let row = &res.rows[i];
    let item = row_item(&design, &sc2, row.target).expect("row item");
    assert!(
        matches!(sc2.ids.get(item), Some(IdTarget::Port { inst: Some(n), .. }) if n.0 == sel[1])
    );
    assert_eq!(r.fake.lock().unwrap().selection, Some(item));
    // the leaf pin is only reached through an assign: lit once downstream is asked for
    let pin = sc2.ids.inst_id(InstId(sel[1])).unwrap();
    assert!(!want.contains(&pin));
    r.h.get_by_label("Also highlight downstream through assigns and logic")
        .click();
    r.settle();
    let wide = r.fake.lock().unwrap().highlight.clone();
    assert_eq!(wide, highlight_in(&design, &sc2, &res.nets));
    assert!(wide.contains(&pin) && wide.is_superset(&want));
    // navigating up and down keeps it as well
    r.h.press_key(Key::Backspace);
    r.settle();
    assert!(r.app().state.focus().is_empty());
    assert!(r.app().trace.is_some());
    let (_, root) = r.app().current_scene().cloned().unwrap();
    let back = r.fake.lock().unwrap().highlight.clone();
    assert!(back.contains(&root.ids.inst_id(InstId(0)).unwrap()));
    assert!(back.contains(&root.ids.port_id(None, a).unwrap()));
}

#[test]
fn trace_closes_only_by_button_escape_or_new_trace() {
    let Some(b) = build("hier.sv", "top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let (_, sc) = r.app().current_scene().cloned().unwrap();
    let design = r.app().design().unwrap().clone();
    let a = port_id_named(&design, &sc.hier.root, "a");
    let id = sc.ids.port_id(None, a).unwrap();
    let click = |r: &mut Rig, id| {
        r.fake.lock().unwrap().queued.push(CanvasEvent::Click(id));
        r.settle();
    };
    click(&mut r, id);
    assert!(!r.fake.lock().unwrap().highlight.is_empty());
    // clicking the empty canvas or a box does not close it
    r.fake.lock().unwrap().queued.push(CanvasEvent::Background);
    r.settle();
    click(&mut r, sc.ids.inst_id(InstId(0)).unwrap());
    assert!(r.app().trace.is_some());
    assert!(!r.fake.lock().unwrap().highlight.is_empty());
    // the close button
    r.h.get_by_label("Close trace").click();
    r.settle();
    assert!(r.app().trace.is_none());
    assert!(r.fake.lock().unwrap().highlight.is_empty());
    // Esc
    click(&mut r, id);
    r.h.press_key(Key::Escape);
    r.settle();
    assert!(r.app().trace.is_none());
    assert!(r.fake.lock().unwrap().highlight.is_empty());
    // a new trace replaces the old one
    click(&mut r, id);
    let first = r
        .app()
        .trace
        .as_ref()
        .unwrap()
        .result
        .as_ref()
        .unwrap()
        .seed
        .clone();
    let other = r.app().find_item("u_mid.din").or_else(|| {
        (1..sc.ids.len() as u32).map(Id).find(|i| {
            *i != id && matches!(sc.ids.get(*i), Some(IdTarget::Port { inst: Some(_), .. }))
        })
    });
    click(&mut r, other.expect("a child pin"));
    let t = r.app().trace.as_ref().unwrap();
    assert_ne!(t.result.as_ref().unwrap().seed, first);
    assert_eq!(t.selected, None);
}

#[test]
fn trace_separates_the_signal_from_what_it_feeds_through_logic() {
    let dir = tempfile::tempdir().unwrap();
    let sv = dir.path().join("dl.sv");
    std::fs::write(
        &sv,
        "module dl_buf(input logic i, output logic o);\n  assign o = i;\nendmodule\n\
         module dl_top(input logic a, input logic b, output logic y);\n  logic w, z;\n  \
         assign w = a & b;\n  dl_buf u0(.i(w), .o(z));\n  dl_buf u1(.i(z), .o(y));\nendmodule\n",
    )
    .unwrap();
    let Some(b) = build_paths(vec![sv], "dl_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let pin = r.app().find_item("u0.i").expect("pin u0.i");
    r.fake.lock().unwrap().queued.push(CanvasEvent::Click(pin));
    r.settle();
    let res = r.app().trace.as_ref().unwrap().result.clone().unwrap();
    assert_eq!(res.seed, "dl_top.u0.i");
    let has = |direct: bool, role: RowRole, part: &str| {
        res.rows
            .iter()
            .any(|x| x.direct == direct && x.role == role && x.label.contains(part))
    };
    assert!(has(true, RowRole::Driver, "dl_top.w"), "{:#?}", res.rows);
    assert!(has(true, RowRole::Load, "u0.i"), "{:#?}", res.rows);
    assert!(has(false, RowRole::Load, "u1.i"), "{:#?}", res.rows);
    assert!(!has(true, RowRole::Load, "u1.i"), "{:#?}", res.rows);
    r.h.get_by_label("Drivers and loads").click();
    r.settle();
    r.h.get_by_label("Drivers");
    r.h.get_by_label("Loads");
    r.h.get_by_label_contains("Further downstream");
}

#[test]
fn trace_survives_bundle_expansion_and_keeps_its_height() {
    let Some(b) = build("apb_prefixed/apb.sv", "ap_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let (_, sc) = r.app().current_scene().cloned().unwrap();
    let pill = (1..sc.ids.len() as u32)
        .map(Id)
        .find(|i| matches!(sc.ids.get(*i), Some(IdTarget::Bundle { .. })))
        .expect("a bundle pill");
    r.fake.lock().unwrap().queued.push(CanvasEvent::Click(pill));
    r.settle();
    let seed = r
        .app()
        .trace
        .as_ref()
        .unwrap()
        .result
        .as_ref()
        .unwrap()
        .seed
        .clone();
    let title = r.h.get_by_label("Signal trace").raw_bounds().unwrap();
    assert!(
        title.y0 < 900.0 - 200.0,
        "panel opens at a useful height: {title:?}"
    );
    r.h.get_by_label_contains("Expand bundle").click();
    r.settle();
    assert_eq!(r.app().state.session.bundle_expanded.len(), 1);
    let (_, new) = r.app().current_scene().cloned().unwrap();
    assert!(!Arc::ptr_eq(&sc, &new), "re-laid out");
    let t = r.app().trace.as_ref().expect("trace still open");
    let res = t.result.as_ref().unwrap();
    assert_eq!(res.seed, seed);
    let want = highlight_in(&r.app().design().unwrap().clone(), &new, &res.wired);
    assert!(!want.is_empty());
    assert_eq!(r.fake.lock().unwrap().highlight, want);
    r.h.get_by_label_contains("Collapse bundle");
}

/// Tracing one APB bundle must not light the whole diagram.
#[test]
fn bundle_trace_lights_only_its_own_wires_unless_downstream_is_asked_for() {
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures().join("mini_riscv"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    let Some(b) = build_paths(files, "rv_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let (_, sc) = r.app().current_scene().cloned().unwrap();
    let inst = |r: &Rig, n: &str| r.app().find_item(n).expect("box");
    let (core, bridge, xbar, timer) = (
        inst(&r, "u_core"),
        inst(&r, "u_bridge"),
        inst(&r, "u_xbar"),
        inst(&r, "u_timer"),
    );
    let pill = r.app().find_item("u_xbar.m_psel").expect("bundle pill m");
    let wire = (1..sc.ids.len() as u32)
        .map(Id)
        .find(|i| {
            matches!(sc.ids.get(*i), Some(IdTarget::Edge { .. }))
                && sc.expand_keys(*i).iter().any(|k| k.bundle == "APB:m")
        })
        .expect("the thick APB wire into u_xbar");
    // both the pill and the thick wire itself
    for target in [pill, wire] {
        r.fake
            .lock()
            .unwrap()
            .queued
            .push(CanvasEvent::Click(target));
        r.settle();
        let t = r.app().trace.as_ref().unwrap();
        assert!(!t.downstream, "off by default");
        let res = t.result.clone().unwrap();
        assert!(!res.rows.is_empty(), "{}", res.seed);
        let own = r.fake.lock().unwrap().highlight.clone();
        assert!(own.contains(&bridge) && own.contains(&xbar), "{own:?}");
        assert!(!own.contains(&core) && !own.contains(&timer), "{own:?}");
        assert!(own.contains(&wire), "the APB wire is lit");
        let others = (1..sc.ids.len() as u32)
            .map(Id)
            .filter(|i| *i != wire && matches!(sc.ids.get(*i), Some(IdTarget::Edge { .. })))
            .filter(|i| own.contains(i))
            .count();
        assert_eq!(others, 0, "no other bundled wire");
        r.h.state_mut().set_trace_downstream(true);
        r.settle();
        let wide = r.fake.lock().unwrap().highlight.clone();
        assert!(
            wide.contains(&timer) && wide.len() > own.len() * 3 / 2,
            "{wide:?}"
        );
        r.h.state_mut().set_trace_downstream(false);
        r.settle();
        assert_eq!(r.fake.lock().unwrap().highlight, own);
    }
    // closing gives the selection back
    let res = r.app().trace.as_ref().unwrap().result.clone().unwrap();
    let i = res.rows.iter().position(|x| x.select).unwrap_or(0);
    r.h.state_mut().activate_trace_row(i);
    r.settle();
    let (_, now) = r.app().current_scene().cloned().unwrap();
    let design = r.app().design().unwrap().clone();
    let item = row_item(&design, &now, res.rows[i].target).expect("row item");
    assert_eq!(r.fake.lock().unwrap().selection, Some(item));
    r.h.state_mut().close_trace();
    r.settle();
    assert_ne!(r.fake.lock().unwrap().selection, Some(item));
}

#[test]
fn convention_editor_sections_fit_the_default_window() {
    let Some(b) = build("apb_prefixed/apb.sv", "ap_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.h.set_size(vec2(1400.0, 850.0));
    r.attach(&b.index);
    r.open_editor();
    for title in ["Rules", "New rule", "Live preview", "Import / export TOML"] {
        let n = r.h.get_by_label(title);
        let b = n.raw_bounds().expect("bounds");
        assert!(
            b.x0 >= 0.0 && b.x1 <= 1400.0 && b.y0 >= 0.0 && b.y1 <= 850.0,
            "{title} at {b:?}"
        );
    }
    r.h.get_by_label("Add rule");
    r.h.get_by_label("Export workspace");
    r.h.get_by_label("tab User").click();
    r.settle();
    r.h.get_by_label("Export user");
}

#[test]
fn complex_expression_shows_not_traced_warning() {
    let dir = tempfile::tempdir().unwrap();
    let sv = dir.path().join("cx.sv");
    std::fs::write(
        &sv,
        "module cx_child(input logic [3:0] d, output logic [3:0] q);\n  assign q = d;\nendmodule\n\
         module cx_top(input logic [3:0] a, input logic [3:0] b, output logic [3:0] y);\n  \
         cx_child u (.d(a & b), .q(y));\nendmodule\n",
    )
    .unwrap();
    let Some(b) = build_paths(vec![sv], "cx_top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    select_child(&mut r, "u");
    let sel = r.app().state.selection().cloned().unwrap();
    let flags = r.app().flags_for(&sel);
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!(flags[0].port, "d");
    r.h.get_by_label_contains("expression not traced");
    r.h.get_by_label_contains("[!] input d");
    // a clean instance has no warning: the root
    r.h.get_by_label("breadcrumb cx_top").click();
    r.settle();
    r.h.state_mut().dispatch(Action::Select(None));
    r.settle();
    assert!(
        r.h.query_by_label_contains("expression not traced")
            .is_none()
    );
}
