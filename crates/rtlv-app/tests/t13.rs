//! T13 interaction tests: moving blocks, multi-selection to bundle rule, suggestions, long
//! values, merged wires and the first view of large modules. Headless egui with the production
//! canvas input code (`RenderCanvas::headless`) and real pointer events. Slang-backed tests skip
//! without slang. Nothing here touches the user's configuration directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::RenderCanvas;
use rtlv_app::editor::Layer;
use rtlv_app::pipeline::Source;
use rtlv_app::state::{Action, NodePath, Session};
use rtlv_db::Design;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};

const SCREEN: [f32; 2] = [1400.0, 900.0];

struct Built {
    dir: tempfile::TempDir,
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
        dir,
    })
}

/// Two blocks, a handful of similarly named ports and one clock.
const PAIR: &str = r#"
module prod (input logic clk_i, output logic foo_alpha, output logic foo_beta,
             output logic foo_gamma, output logic foo_delta, output logic other);
  assign foo_alpha = clk_i;
  assign foo_beta = clk_i;
  assign foo_gamma = clk_i;
  assign foo_delta = clk_i;
  assign other = clk_i;
endmodule
module cons (input logic clk_i, input logic foo_alpha, input logic foo_beta,
             input logic foo_gamma, input logic foo_delta, input logic other,
             output logic seen);
  assign seen = foo_alpha & foo_beta & foo_gamma & foo_delta & other & clk_i;
endmodule
module pair (input logic clk_i, output logic seen);
  logic a, b, c, d, e;
  prod u_prod (.clk_i, .foo_alpha(a), .foo_beta(b), .foo_gamma(c), .foo_delta(d), .other(e));
  cons u_cons (.clk_i, .foo_alpha(a), .foo_beta(b), .foo_gamma(c), .foo_delta(d), .other(e),
               .seen);
endmodule
"#;

struct Rig {
    h: Harness<'static, App>,
}

fn rig(session: Session, session_path: Option<PathBuf>) -> Rig {
    let app = App::new(Box::new(RenderCanvas::headless()), session, session_path);
    let h = Harness::builder()
        .with_size(vec2(SCREEN[0], SCREEN[1]))
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(600)
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    Rig { h }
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
    fn item(&self, name: &str) -> Rect {
        self.app()
            .item_screen_rect(name)
            .unwrap_or_else(|| panic!("no item {name}"))
    }
    /// Where an item sits in the scene (independent of the camera).
    fn world(&self, name: &str) -> [f32; 4] {
        let id = self.app().find_item(name).expect(name);
        let (_, sc) = self.app().current_scene().unwrap();
        sc.movable().iter().find(|m| m.1 == id).expect(name).2
    }
    fn event(&mut self, e: Event) {
        self.h.input_mut().events.push(e);
        self.h.step();
    }
    fn button(&mut self, p: Pos2, pressed: bool, modifiers: Modifiers) {
        self.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        });
    }
    fn click_at(&mut self, p: Pos2, modifiers: Modifiers) {
        self.h.input_mut().modifiers = modifiers;
        // far apart in time: never read as a double click
        self.h.run_steps(30);
        self.event(Event::PointerMoved(p));
        self.button(p, true, modifiers);
        self.button(p, false, modifiers);
        self.h.input_mut().modifiers = Modifiers::NONE;
        self.settle();
    }
    /// Press, move in steps, (optionally) release.
    fn drag(&mut self, from: Pos2, to: Pos2, modifiers: Modifiers, release: bool) {
        self.h.input_mut().modifiers = modifiers;
        self.h.run_steps(30);
        self.event(Event::PointerMoved(from));
        self.button(from, true, modifiers);
        for k in 1..=8 {
            self.event(Event::PointerMoved(from.lerp(to, k as f32 / 8.0)));
        }
        // rest before letting go: no inertia
        self.h.run_steps(12);
        if release {
            self.button(to, false, modifiers);
            self.h.input_mut().modifiers = Modifiers::NONE;
            self.settle();
        }
    }
    fn label(&self, l: &str) -> bool {
        self.h.query_by_label_contains(l).is_some()
    }
}

/// A point on the header of a box.
fn header(r: Rect) -> Pos2 {
    pos2(r.center().x, r.top() + 6.0)
}

fn moved_by(a: [f32; 4], b: [f32; 4]) -> f32 {
    (a[0] - b[0]).abs() + (a[1] - b[1]).abs()
}

#[test]
fn drag_moves_a_block_persists_restores_undoes_and_resets() {
    let Some(b) = build(PAIR, "pair") else { return };
    let project = b.dir.path().join("proj");
    let layout = project.join("rtlv-layout.json");
    let mut r = rig(Session::default(), None);
    r.app_mut().set_project_dir(Some(project.clone()));
    r.attach(&b.index);
    let auto = r.world("u_cons");
    let other = r.world("u_prod");
    let grab = header(r.item("u_cons"));

    // while the button is held the block follows the pointer (live reroute), nothing is saved
    r.drag(grab, grab + vec2(90.0, 120.0), Modifiers::NONE, false);
    let shown = r.item("u_cons");
    assert!(
        header(shown).distance(grab + vec2(90.0, 120.0)) < 4.0,
        "{shown:?}"
    );
    assert!(!layout.exists());
    r.button(grab + vec2(90.0, 120.0), false, Modifiers::NONE);
    r.settle();
    let moved = r.world("u_cons");
    assert!(moved_by(moved, auto) > 50.0, "{auto:?} -> {moved:?}");
    assert_eq!(r.world("u_prod"), other, "the others stay");
    assert!(layout.exists());
    let text = std::fs::read_to_string(&layout).unwrap();
    assert!(text.contains("u_cons") && text.contains("pair"), "{text}");
    assert!(r.app().state.selection().is_none(), "a drag is not a click");

    // survives a convention change (the scene builder is replaced) and expand / collapse
    let ws = b.dir.path().join("ws.toml");
    std::fs::write(
        &ws,
        "schema_version = 1\n[[bundle]]\nname = \"foo\"\nmatch = '^foo_(?P<sig>.+)$'\n",
    )
    .unwrap();
    r.app_mut().set_convention_files(None, Some(ws));
    r.settle();
    assert!(r.app().scene_bundle_count() >= 1);
    assert_eq!(r.world("u_cons")[..2], moved[..2]);
    r.app_mut().expand_all_bundles();
    r.settle();
    assert_eq!(r.app().scene_bundle_count(), 0, "expanded");
    assert_eq!(r.world("u_cons")[..2], moved[..2]);
    r.app_mut().dispatch(Action::CollapseAllBundles);
    r.settle();
    assert_eq!(r.world("u_cons")[..2], moved[..2]);
    r.app_mut().set_convention_files(None, None);
    r.settle();

    // restart: a fresh app on the same project
    let mut again = rig(Session::default(), None);
    again.app_mut().set_project_dir(Some(project.clone()));
    again.attach(&b.index);
    assert_eq!(again.world("u_cons")[..2], moved[..2]);

    // Ctrl+Z
    r.h.press_key_modifiers(Modifiers::COMMAND, Key::Z);
    r.settle();
    assert_eq!(r.world("u_cons")[..2], auto[..2]);
    assert!(!layout.exists(), "nothing arranged: no file");

    // move a boundary tag and a block, then "Reset layout" through the floating button
    let tag = r.world("seen");
    let at = r.item("seen").center();
    r.drag(at, at + vec2(0.0, 90.0), Modifiers::NONE, true);
    assert!(moved_by(r.world("seen"), tag) > 30.0);
    let grab = header(r.item("u_prod"));
    r.drag(grab, grab + vec2(0.0, 100.0), Modifiers::NONE, true);
    assert!(r.app().is_arranged());
    r.h.get_by_label("Reset layout").click();
    r.settle();
    assert!(!r.app().is_arranged());
    assert_eq!(r.world("seen")[..2], tag[..2]);
    assert_eq!(r.world("u_prod")[..2], other[..2]);
    // the reset itself can be undone
    r.app_mut().undo_layout();
    r.settle();
    assert!(r.app().is_arranged());
}

#[test]
fn drag_on_empty_canvas_pans_and_clicks_still_select_and_dive() {
    let Some(b) = build(PAIR, "pair") else { return };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let before = r.app().view_info().unwrap();
    let world = r.world("u_cons");
    // top right corner of the canvas: no item there
    let empty = pos2(r.app().info_rect.unwrap().left() - 25.0, 80.0);
    r.drag(empty, empty + vec2(-120.0, 70.0), Modifiers::NONE, true);
    let after = r.app().view_info().unwrap();
    assert!((after.target[0] - before.target[0]).abs() > 20.0, "panned");
    assert!(!after.following_fit);
    assert_eq!(r.world("u_cons"), world);
    assert!(!r.app().can_undo_layout());

    r.click_at(header(r.item("u_cons")), Modifiers::NONE);
    assert_eq!(r.app().state.selection().map(Vec::len), Some(1));
    assert!(!r.app().can_undo_layout(), "a click does not move");

    r.h.run_steps(40);
    let p = header(r.item("u_prod"));
    r.event(Event::PointerMoved(p));
    for _ in 0..2 {
        r.button(p, true, Modifiers::NONE);
        r.button(p, false, Modifiers::NONE);
    }
    r.settle();
    assert_eq!(r.app().state.focus().len(), 1, "double click dives");
}

#[test]
fn a_bad_layout_file_is_reported_and_left_alone() {
    let Some(b) = build(PAIR, "pair") else { return };
    let project = b.dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("rtlv-layout.json"), "{ nonsense").unwrap();
    let mut r = rig(Session::default(), None);
    r.app_mut().set_project_dir(Some(project.clone()));
    r.attach(&b.index);
    assert!(r.label("rtlv-layout.json left untouched"));
    let grab = header(r.item("u_cons"));
    r.drag(grab, grab + vec2(0.0, 100.0), Modifiers::NONE, true);
    assert_eq!(
        std::fs::read_to_string(project.join("rtlv-layout.json")).unwrap(),
        "{ nonsense"
    );
    assert!(r.app().is_arranged(), "moving still works, in memory");
}

#[test]
fn project_dir_holds_layout_and_workspace_rules_and_reads_the_old_file() {
    let Some(b) = build(PAIR, "pair") else { return };
    let db = b.index.parent().unwrap().to_owned();
    let old = db.join("rtlv-conventions.toml");
    std::fs::write(
        &old,
        "schema_version = 1\n[[bundle]]\nname = \"OLD\"\nmatch = '^foo_(?P<sig>alpha|beta)$'\n",
    )
    .unwrap();
    let project = b.dir.path().join("elsewhere");
    let mut r = rig(Session::default(), None);
    let a = r.app_mut();
    a.set_project_override(Some(project.clone()));
    a.enable_convention_files_with(Some(b.dir.path().join("cfg/rtlv-conventions.toml")));
    let ctx = r.h.ctx.clone();
    r.app_mut().start(&ctx, Source::Design(db.clone()));
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(10));
        r.h.run_steps(1);
        if r.app().current_scene().is_some() {
            break;
        }
    }
    r.settle();
    assert_eq!(r.app().project_dir(), Some(project.as_path()));
    assert_eq!(r.app().editor.workspace.len(), 1, "old file read");
    assert_eq!(
        r.app().editor.workspace_path,
        Some(project.join("rtlv-conventions.toml"))
    );
    let grab = header(r.item("u_cons"));
    r.drag(grab, grab + vec2(0.0, 100.0), Modifiers::NONE, true);
    assert!(project.join("rtlv-layout.json").exists());
    assert!(!db.join("rtlv-layout.json").exists());

    // without --project the design directory is the project
    let mut d = rig(Session::default(), None);
    d.app_mut().enable_convention_files_with(None);
    let ctx = d.h.ctx.clone();
    d.app_mut().start(&ctx, Source::Design(db.clone()));
    assert_eq!(d.app().project_dir(), Some(db.as_path()));
    assert_eq!(d.app().editor.workspace_path, Some(old));
}

#[test]
fn ctrl_click_and_shift_drag_select_signals_and_save_a_bundle_rule() {
    let Some(b) = build(PAIR, "pair") else { return };
    let user = b.dir.path().join("cfg/rtlv-conventions.toml");
    let ws = b.dir.path().join("ws/rtlv-conventions.toml");
    let mut r = rig(Session::default(), None);
    r.app_mut()
        .set_convention_files(Some(user.clone()), Some(ws.clone()));
    r.attach(&b.index);
    assert_eq!(r.app().scene_bundle_count(), 0);

    // Ctrl-click two pins, then toggle one off and on again
    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    r.click_at(r.item("u_prod.foo_alpha").center(), ctrl);
    assert_eq!(r.app().selected_signals(), ["foo_alpha"]);
    r.click_at(r.item("u_prod.foo_beta").center(), Modifiers::SHIFT);
    assert_eq!(r.app().selected_signals(), ["foo_alpha", "foo_beta"]);
    assert!(r.label("2 signals selected"));
    assert!(r.app().marked_items().len() >= 2);
    r.click_at(r.item("u_prod.foo_beta").center(), ctrl);
    assert_eq!(r.app().selected_signals(), ["foo_alpha"]);
    r.h.press_key(Key::Escape);
    r.settle();
    assert!(r.app().selected_signals().is_empty());
    assert!(!r.label("selected in"));

    // Shift-drag a box over three pins of one block
    let a = r.item("u_prod.foo_alpha").center();
    let c = r.item("u_prod.foo_gamma").center();
    let area = Rect::from_two_pos(a, c).expand2(vec2(2.0, 1.0));
    r.drag(area.min, area.max, Modifiers::SHIFT, true);
    assert_eq!(
        r.app().selected_signals(),
        ["foo_alpha", "foo_beta", "foo_gamma"]
    );
    assert!(!r.app().can_undo_layout(), "a box selection moves nothing");

    r.h.get_by_label("Create bundle").click();
    r.settle();
    let d = r.app().dialog.clone().expect("dialog");
    assert_eq!(d.def_name, "prod");
    let c = d.candidate().expect("candidates");
    assert!(c.is_exact(), "an exact candidate is preselected: {c:?}");
    r.h.get_by_label_contains("matches 3");
    r.h.get_by_label_contains("extras 0");
    r.h.get_by_label_contains("misses 0");
    r.h.get_by_label_contains("[[bundle]]");
    // another candidate shows what else it would catch
    let n = d.candidates.as_ref().unwrap().as_ref().unwrap().len();
    assert!(n > 1);
    let broad = d
        .candidates
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap()
        .iter()
        .position(|c| !c.extras.is_empty())
        .expect("a candidate that also takes foo_delta");
    r.app_mut().choose_candidate(broad);
    r.settle();
    r.h.get_by_label_contains("extras 1");
    r.app_mut().choose_candidate(d.chosen);
    // a preset's name: warned about
    r.app_mut().set_bundle_name("APB");
    r.settle();
    assert!(r.label("saving to user replaces the preset rule `APB`"));
    r.app_mut().set_bundle_name("foo3");
    r.settle();
    assert!(!r.label("replaces the preset"));
    assert!(!ws.exists(), "nothing written before saving");
    r.h.get_by_label("Save to workspace").click();
    r.settle();
    assert!(r.app().dialog.is_none() && r.app().selected_signals().is_empty());
    let text = std::fs::read_to_string(&ws).unwrap();
    assert!(text.contains("name = \"foo3\""), "{text}");
    assert!(!user.exists());
    assert!(
        r.app().scene_bundle_count() >= 1,
        "the view updated at once"
    );

    // saving to the user file
    let a = r.item("u_cons.foo_delta").center();
    r.click_at(a, ctrl);
    r.click_at(r.item("u_cons.other").center(), ctrl);
    r.app_mut().open_bundle_dialog();
    r.settle();
    r.app_mut().save_bundle(Layer::User);
    r.settle();
    assert!(
        std::fs::read_to_string(&user)
            .unwrap()
            .contains("[[bundle]]")
    );
}

#[test]
fn a_plain_click_is_extended_by_ctrl_click_and_background_clears() {
    let Some(b) = build(PAIR, "pair") else { return };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    r.click_at(r.item("u_prod.foo_alpha").center(), Modifiers::NONE);
    assert!(r.app().selected_signals().is_empty());
    r.click_at(r.item("u_prod.foo_beta").center(), Modifiers::SHIFT);
    assert_eq!(r.app().selected_signals(), ["foo_alpha", "foo_beta"]);
    let empty = pos2(r.app().info_rect.unwrap().left() - 25.0, 80.0);
    r.click_at(empty, Modifiers::NONE);
    assert!(r.app().selected_signals().is_empty());
}

#[test]
fn suggestions_preview_accept_and_dismiss() {
    let Some(b) = build(PAIR, "pair") else { return };
    let ws = b.dir.path().join("ws/rtlv-conventions.toml");
    let session = b.dir.path().join("session.json");
    let mut r = rig(Session::default(), Some(session.clone()));
    r.app_mut().set_convention_files(None, Some(ws.clone()));
    r.attach(&b.index);
    r.click_at(header(r.item("u_prod")), Modifiers::NONE);
    let first = r.app().suggestion_rows()[0].clone();
    assert_eq!(first.suggestion.name, "foo");
    assert_eq!(first.names.len(), 4);
    r.h.get_by_label_contains("Suggestions (");
    assert!(!ws.exists(), "nothing applied by proposing");
    assert_eq!(r.app().scene_bundle_count(), 0);

    assert!(r.app().marked_items().is_empty());
    r.h.get_by_label("preview suggestion foo").click();
    r.settle();
    assert!(r.app().marked_items().len() >= 4, "members are marked");
    r.h.get_by_label("preview suggestion foo");
    assert_eq!(r.app().scene_bundle_count(), 0, "preview only highlights");
    assert!(!ws.exists());

    // folding
    r.h.get_by_label("toggle suggestions").click();
    r.settle();
    assert!(!r.label("preview suggestion foo"));
    r.h.get_by_label("toggle suggestions").click();
    r.settle();

    // dismiss: gone, and still gone after a restart
    r.h.get_by_label("dismiss foo").click();
    r.settle();
    assert!(
        r.app()
            .suggestion_rows()
            .iter()
            .all(|s| s.suggestion.name != "foo")
    );
    let (saved, _) = Session::load(&session);
    assert!(saved.dismissed.contains(&first.suggestion.fingerprint));
    let mut again = rig(saved, Some(session.clone()));
    again.attach(&b.index);
    assert!(!again.label("dismiss foo"));
    again.h.get_by_label("Restore 1 dismissed").click();
    again.settle();

    // accept: written and applied at once
    again.app_mut().set_convention_files(None, Some(ws.clone()));
    again.settle();
    again.h.get_by_label("accept foo to workspace").click();
    again.settle();
    assert!(std::fs::read_to_string(&ws).unwrap().contains("foo"));
    assert!(again.app().scene_bundle_count() >= 1);
    assert!(
        again
            .app()
            .suggestion_rows()
            .iter()
            .all(|s| s.suggestion.name != "foo"),
        "bundled ports are not suggested again"
    );
}

/// Wide literals beyond 1024 bits are stored as their size only (ADR-0010), so the long value
/// is an array of narrower ones.
fn long_values() -> String {
    let fields: String = (0..300)
        .map(|i| format!("logic [7:0] field_{i:03}; "))
        .collect();
    let inst = format!("u_{}", "very_long_instance_name_".repeat(12));
    let module = format!("deep_{}", "module_name_".repeat(10));
    format!(
        "typedef struct packed {{ {fields} }} wide_t;\n\
         module {module} #(parameter logic [1023:0] CFG [21] = '{{default: '0}},\n\
             parameter type T = wide_t,\n\
             parameter type U = struct packed {{ {fields} }},\n\
             parameter int A_VERY_LONG_PARAMETER_NAME_THAT_GOES_ON_AND_ON_AND_ON = 3,\n\
             parameter int PMPGranularityNumber = 0, parameter logic [31:0] PMPRegions = 0)\n\
           (input logic clk_i, input T cfg_i, output logic y_o);\n\
           assign y_o = clk_i ^ CFG[0][0] ^ cfg_i.field_000[0];\n\
         endmodule\n\
         module top(input logic clk_i, input wide_t w, output logic y);\n\
           {module} #(.CFG('{{default: {{1024{{1'b1}}}}}}), .PMPGranularityNumber(123456789),\n\
             .PMPRegions(32'hdeadbeef), .A_VERY_LONG_PARAMETER_NAME_THAT_GOES_ON_AND_ON_AND_ON(7)) {inst} (.clk_i, .cfg_i(w), .y_o(y));\n\
         endmodule\n"
    )
}

/// Every accessible widget that starts inside the info panel must also end inside it.
fn assert_inside_info(r: &Rig) {
    use egui_kittest::kittest::by;
    let panel = r.app().info_rect.unwrap();
    assert!(panel.right() <= SCREEN[0] + 0.5, "{panel:?}");
    let ppp = r.h.ctx.pixels_per_point() as f64;
    let mut seen = 0;
    for n in r.h.query_all(by().predicate(|_| true)) {
        let Some(b) = n.raw_bounds() else { continue };
        let (left, right) = ((b.x0 / ppp) as f32, (b.x1 / ppp) as f32);
        if left >= panel.left() && right - left < SCREEN[0] - 1.0 {
            seen += 1;
            assert!(
                right <= panel.right() + 1.0,
                "{:?} sticks out of {panel:?}: {b:?}",
                n.label()
            );
        }
    }
    assert!(seen > 10, "only {seen} widgets checked");
}

#[test]
fn long_parameters_and_paths_never_widen_the_info_panel() {
    let Some(b) = build(&long_values(), "top") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let width = r.app().info_rect.unwrap().width();
    r.app_mut().dispatch(Action::Reveal(NodePath::from([0])));
    r.settle();
    let info = r.app().info_for(&vec![0]).expect("info").clone();
    let cfg = info.params.iter().find(|p| p.0 == "CFG").expect("CFG");
    assert!(cfg.1.len() > 5000, "{}", cfg.1.len());
    assert_eq!(r.app().info_rect.unwrap().width(), width);
    assert_inside_info(&r);
    assert!(
        r.h.query_all_by_label_contains("\u{2026}").count() > 0,
        "summarized"
    );
    assert!(
        r.h.query_all_by_label("override").count() >= 3,
        "overridden rows"
    );
    assert!(!r.label(&cfg.1), "not shown in full");

    r.h.get_by_label("copy parameter CFG").click();
    r.settle();
    assert_eq!(r.app().last_copied.as_deref(), Some(cfg.1.as_str()));
    r.h.get_by_label("expand parameter CFG").click();
    r.settle();
    r.h.get_by_label("collapse parameter CFG");
    assert_eq!(r.app().info_rect.unwrap().width(), width);
    assert_inside_info(&r);
    // a named type is shown without its structural hash, a long one is summarized
    let t = info.params.iter().find(|p| p.0 == "T").expect("T");
    assert!(t.1.starts_with("wide_t#"), "{}", t.1);
    r.h.get_by_label("wide_t");
    assert!(!r.label("wide_t#"));
    assert!(r.label("struct (300 fields)"));
    for what in ["parameter U", "instance path"] {
        r.h.get_by_label(format!("expand {what}").as_str()).click();
        r.settle();
        assert_eq!(r.app().info_rect.unwrap().width(), width, "{what}");
        assert_inside_info(&r);
    }
    r.h.get_by_label("copy instance path").click();
    r.settle();
    assert_eq!(
        r.app().last_copied.as_deref(),
        Some(info.instance_path.as_str())
    );
    r.h.get_by_label("collapse parameter CFG").click();
    r.settle();
    r.h.get_by_label("expand parameter CFG");
    // nor in a small window
    let mut small = rig(Session::default(), None);
    small.h.set_size(vec2(760.0, 480.0));
    small.attach(&b.index);
    let narrow = small.app().info_rect.unwrap().width();
    small
        .app_mut()
        .dispatch(Action::Reveal(NodePath::from([0])));
    small.settle();
    small.app_mut().toggle_long("param CFG");
    small.settle();
    assert_eq!(small.app().info_rect.unwrap().width(), narrow);
}

#[test]
fn a_merged_wire_lists_its_signals_and_expands_from_the_trace_panel() {
    let names = [
        "apple", "banana", "cherry", "grape", "lemon", "mango", "olive", "peach", "plum",
    ];
    let outs: Vec<String> = names.iter().map(|n| format!("output logic {n}")).collect();
    let ins: Vec<String> = names.iter().map(|n| format!("input logic {n}")).collect();
    let drive: String = names
        .iter()
        .map(|n| format!("assign {n} = 1'b0; "))
        .collect();
    let conns: Vec<String> = names.iter().map(|n| format!(".{n}({n})")).collect();
    let conns = conns.join(", ");
    let sv = format!(
        "module src({}); {drive} endmodule\n\
         module dst({}, output logic y); assign y = {}; endmodule\n\
         module top(output logic y); logic {}; src u_src({conns}); dst u_dst({conns}, .y(y));\n\
         endmodule\n",
        outs.join(", "),
        ins.join(", "),
        names.join(" ^ "),
        names.join(", "),
    );
    let Some(b) = build(&sv, "top") else { return };
    let mut r = rig(Session::default(), None);
    r.attach(&b.index);
    let (_, sc) = r.app().current_scene().unwrap();
    let wire = (1..sc.ids.len() as u32)
        .map(rtlv_render::Id)
        .find(|id| sc.merged(*id).is_some())
        .expect("a merged wire");
    r.app_mut()
        .inject_canvas_event(rtlv_app::canvas::CanvasEvent::Click(wire));
    r.settle();
    r.h.get_by_label_contains("Signals in this wire (9)");
    for n in names {
        assert!(r.h.query_all_by_label(n).next().is_some(), "{n}");
    }
    let before = r.app().current_scene().unwrap().1.merges();
    assert!(before.iter().all(|m| !m.expanded));
    r.h.get_by_label("Expand merged wires").click();
    r.settle();
    let after = r.app().current_scene().unwrap().1.merges();
    assert!(after.iter().all(|m| m.expanded), "{after:?}");
    r.h.get_by_label("Collapse merged wires");
}

#[test]
fn a_large_module_opens_readable_on_the_inputs_side_and_f_shows_all() {
    let n = 140;
    let nets: String = (0..=n).map(|i| format!("logic [3:0] n{i}; ")).collect();
    let chain: String = (0..n)
        .map(|i| format!("stage u_stage_number_{i} (.d(n{i}), .q(n{})); ", i + 1))
        .collect();
    let sv = format!(
        "module stage(input logic [3:0] d, output logic [3:0] q); assign q = ~d; endmodule\n\
         module long_chain(input logic [3:0] first, output logic [3:0] last);\n\
         {nets} assign n0 = first; {chain} assign last = n{n}; endmodule\n"
    );
    let Some(b) = build(&sv, "long_chain") else {
        return;
    };
    let mut r = rig(Session::default(), None);
    // 140 identical blocks would form one instance group (ADR-0015): this is about a module
    // that is large as drawn, so auto groups are off
    let ws = b.dir.path().join("ws.toml");
    std::fs::write(
        &ws,
        "schema_version = 1\n[instance_groups]\nmin_members = 0\n",
    )
    .unwrap();
    r.app_mut().set_convention_files(None, Some(ws));
    r.attach(&b.index);
    let v = r.app().view_info().unwrap();
    assert!(v.cropped && v.zoom > v.fit_zoom * 1.5, "{v:?}");
    r.h.get_by_label_contains("drag to pan");
    // the left edge of the module (its inputs) is in view
    let first = r.item("first");
    let panel = r.app().info_rect.unwrap();
    assert!(
        first.left() > 100.0 && first.right() < panel.left(),
        "{first:?}"
    );
    // a resize keeps the readable view
    r.h.set_size(vec2(1500.0, 900.0));
    r.settle();
    assert!(r.app().view_info().unwrap().cropped);
    r.h.press_key(Key::F);
    r.settle();
    let all = r.app().view_info().unwrap();
    assert!(
        !all.cropped && (all.zoom - all.fit_zoom).abs() < all.fit_zoom * 0.02,
        "{all:?}"
    );
    assert!(!r.label("Large module"));
}
