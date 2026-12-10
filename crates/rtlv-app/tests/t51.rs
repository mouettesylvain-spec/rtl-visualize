//! T51c instance groups in the app (ADR-0015): expand / collapse by chevron, double-click and
//! Enter (session), Group / Ungroup of selected blocks (project file), the context menu, tree
//! group nodes, search reveal and the scripted-step API. Headless egui with the production
//! canvas input code (`RenderCanvas::headless`) and real pointer events; skipped without slang.
//! Nothing here touches the user's configuration directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::{CanvasEvent, RenderCanvas};
use rtlv_app::state::{Action, NodePath, Session};
use rtlv_db::Design;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};

/// Ten lanes of one definition (an auto group), three single blocks of another.
const LANES: &str = r#"
module lane (input logic a, output logic y);
  assign y = ~a;
endmodule
module blk (input logic a, output logic y);
  assign y = a;
endmodule
module top (input logic [9:0] i, output logic [9:0] o, output logic z);
  logic p, q;
  lane u_lane_0 (.a(i[0]), .y(o[0]));
  lane u_lane_1 (.a(i[1]), .y(o[1]));
  lane u_lane_2 (.a(i[2]), .y(o[2]));
  lane u_lane_3 (.a(i[3]), .y(o[3]));
  lane u_lane_4 (.a(i[4]), .y(o[4]));
  lane u_lane_5 (.a(i[5]), .y(o[5]));
  lane u_lane_6 (.a(i[6]), .y(o[6]));
  lane u_lane_7 (.a(i[7]), .y(o[7]));
  lane u_lane_8 (.a(i[8]), .y(o[8]));
  lane u_lane_9 (.a(i[9]), .y(o[9]));
  blk u_x (.a(i[0]), .y(p));
  blk u_y (.a(p), .y(q));
  blk u_z (.a(q), .y(z));
endmodule
"#;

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

struct Rig {
    h: Harness<'static, App>,
}

fn rig(session: Session, session_path: Option<PathBuf>, project: Option<PathBuf>) -> Rig {
    let mut app = App::new(Box::new(RenderCanvas::headless()), session, session_path);
    app.set_project_dir(project);
    let h = Harness::builder()
        .with_size(vec2(1400.0, 900.0))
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
    fn lanes(&self) -> rtlv_scene::GroupView {
        self.app().find_group("u_lane_*").expect("the lanes group")
    }
    fn rect(&self, name: &str) -> Rect {
        let id = self.app().find_item(name).expect(name);
        self.app().id_screen_rect(id).expect(name)
    }
    fn event(&mut self, e: Event) {
        self.h.input_mut().events.push(e);
        self.h.step();
    }
    fn press(&mut self, p: Pos2, button: PointerButton, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.event(Event::PointerButton {
                pos: p,
                button,
                pressed,
                modifiers,
            });
        }
    }
    fn click_at(&mut self, p: Pos2, modifiers: Modifiers) {
        self.h.input_mut().modifiers = modifiers;
        // far apart in time: never read as a double click
        self.h.run_steps(30);
        self.event(Event::PointerMoved(p));
        self.press(p, PointerButton::Primary, modifiers);
        self.h.input_mut().modifiers = Modifiers::NONE;
        self.settle();
    }
    fn double_click_at(&mut self, p: Pos2) {
        self.h.run_steps(30);
        self.event(Event::PointerMoved(p));
        self.press(p, PointerButton::Primary, Modifiers::NONE);
        self.press(p, PointerButton::Primary, Modifiers::NONE);
        self.settle();
    }
    fn right_click_at(&mut self, p: Pos2) {
        self.h.run_steps(30);
        self.event(Event::PointerMoved(p));
        self.press(p, PointerButton::Secondary, Modifiers::NONE);
        self.settle();
    }
    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.h.input_mut().modifiers = modifiers;
        for pressed in [true, false] {
            self.event(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
        }
        self.h.input_mut().modifiers = Modifiers::NONE;
        self.settle();
    }
    fn label(&self, l: &str) -> bool {
        self.h.query_all_by_label_contains(l).next().is_some()
    }
    fn tree_rows(&self, name: &str) -> usize {
        self.h.query_all_by_label(name).count()
    }
}

/// Path of an instance of the top by name.
fn path_of(b: &Built, name: &str) -> NodePath {
    let d = Design::open(&b.index).unwrap();
    let key = d.roots()[0].1;
    let db = d.module(&key).unwrap();
    let i = db
        .instances
        .iter()
        .position(|i| db.string(i.name) == name)
        .expect(name);
    vec![i as u32]
}

fn ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    }
}

#[test]
fn a_group_is_collapsed_by_default_and_toggles_by_chevron_double_click_and_enter() {
    let Some(b) = build(LANES, "top") else { return };
    let session = b.dir.path().join("session.json");
    let mut r = rig(Session::default(), Some(session.clone()), None);
    r.attach(&b.index);
    let g = r.lanes();
    assert_eq!((g.insts.len(), g.expanded, g.user), (10, false, false));
    assert!(
        r.app()
            .find_item("u_lane_3")
            .is_some_and(|id| Some(id) == g.box_id)
    );

    // chevron click: expanded, remembered in the session file
    let chevron = r.app().find_item("chevron:u_lane_*").expect("chevron");
    r.app_mut().inject_canvas_event(CanvasEvent::Click(chevron));
    r.settle();
    assert!(r.lanes().expanded);
    assert_ne!(
        r.app().find_item("u_lane_3"),
        r.lanes().box_id,
        "members drawn"
    );
    let saved = Session::load(&session).0;
    assert!(saved.groups_expanded["top"].contains(&g.id), "{saved:?}");

    // a restart shows it expanded
    let mut again = rig(saved, None, None);
    again.attach(&b.index);
    assert!(again.lanes().expanded);

    // the frame's chevron collapses it again
    let chevron = r.app().find_item("chevron:u_lane_*").expect("chevron");
    r.app_mut().inject_canvas_event(CanvasEvent::Click(chevron));
    r.settle();
    assert!(!r.lanes().expanded);
    assert!(Session::load(&session).0.groups_expanded.is_empty());

    // double-click on the box
    let at = r.rect("group:u_lane_*").center();
    r.double_click_at(at);
    assert!(r.lanes().expanded, "double-click expands");
    assert!(r.app().state.focus().is_empty(), "and does not dive");
    let chevron = r.app().find_item("chevron:u_lane_*").expect("chevron");
    r.app_mut().inject_canvas_event(CanvasEvent::Click(chevron));
    r.settle();

    // click selects the group (info card), Enter flips it
    let at = r.rect("group:u_lane_*").center();
    r.click_at(at, Modifiers::NONE);
    assert_eq!(r.app().selected_group().map(|g| g.id), Some(g.id.clone()));
    assert!(r.label("×10 lane"), "the info panel shows the group");
    r.key(Key::Enter, Modifiers::NONE);
    assert!(r.lanes().expanded, "Enter expands");
    assert!(r.app().state.focus().is_empty());
    r.key(Key::Enter, Modifiers::NONE);
    assert!(!r.lanes().expanded, "Enter collapses");
    r.key(Key::Escape, Modifiers::NONE);
    assert!(r.app().selected_group().is_none());

    // scripted `group=` by label or id
    assert!(r.app_mut().toggle_group("u_lane_*"));
    r.settle();
    assert!(r.lanes().expanded);
    assert!(r.app_mut().toggle_group(&g.id));
    r.settle();
    assert!(!r.lanes().expanded);
    assert!(!r.app_mut().toggle_group("no_such_group"));
}

#[test]
fn selected_blocks_group_and_ungroup_and_persist_in_the_project_file() {
    let Some(b) = build(LANES, "top") else { return };
    let project = b.dir.path().join("proj");
    let layout = project.join("rtlv-layout.json");
    let mut r = rig(Session::default(), None, Some(project.clone()));
    r.attach(&b.index);
    assert_eq!(r.app().groups().len(), 1);

    // plain click, then Ctrl-click: two blocks -> the bar offers "Group"
    r.click_at(r.rect("u_x").center(), Modifiers::NONE);
    r.click_at(r.rect("u_y").center(), ctrl());
    assert_eq!(r.app().picked_block_names(), ["u_x", "u_y"]);
    assert!(r.label("2 blocks selected"));
    r.h.get_by_label("Group").click();
    r.settle();
    let user = r.app().find_group("user:group").expect("user group");
    assert_eq!(
        (user.members.clone(), user.user),
        (vec!["u_x".to_owned(), "u_y".into()], true)
    );
    assert!(!user.expanded);
    let text = std::fs::read_to_string(&layout).unwrap();
    assert!(
        text.contains("\"groups\"") && text.contains("u_x"),
        "{text}"
    );
    assert!(!r.label("2 blocks selected"));

    // undo and redo by Ctrl+G with the blocks selected again
    r.app_mut().undo_layout();
    r.settle();
    assert!(r.app().find_group("user:group").is_none());
    r.click_at(r.rect("u_y").center(), Modifiers::NONE);
    r.click_at(r.rect("u_z").center(), Modifiers::SHIFT);
    r.key(Key::G, ctrl());
    assert_eq!(
        r.app().find_group("user:group").map(|g| g.members),
        Some(vec!["u_y".to_owned(), "u_z".into()])
    );

    // a restart on the same project keeps it
    let mut again = rig(Session::default(), None, Some(project.clone()));
    again.attach(&b.index);
    assert!(again.app().find_group("user:group").is_some());

    // ungroup the user group from the info card: deleted
    let at = r.rect("group:user:group").center();
    r.click_at(at, Modifiers::NONE);
    r.h.get_by_label("Ungroup").click();
    r.settle();
    assert!(r.app().find_group("user:group").is_none());

    // ungroup the auto group with Ctrl+Shift+G: dismissed, remembered
    let auto = r.lanes();
    let at = r.rect("group:u_lane_*").center();
    r.click_at(at, Modifiers::NONE);
    r.key(Key::G, ctrl() | Modifiers::SHIFT);
    assert!(r.app().groups().is_empty());
    let text = std::fs::read_to_string(&layout).unwrap();
    assert!(
        text.contains("dismissed_groups") && text.contains(&auto.id),
        "{text}"
    );
    let mut again = rig(Session::default(), None, Some(project.clone()));
    again.attach(&b.index);
    assert!(again.app().groups().is_empty(), "dismissal kept");

    // "Reset layout" brings the automatic grouping back
    r.app_mut().reset_layout();
    r.settle();
    assert!(r.app().find_group("u_lane_*").is_some());

    // scripted `groupsel=`
    let id = r
        .app_mut()
        .group_instances(&["u_x".into(), "u_z".into()], None)
        .unwrap();
    r.settle();
    assert_eq!(id, "user:group");
    assert_eq!(r.app().find_group(&id).unwrap().insts.len(), 2);
}

#[test]
fn the_context_menu_expands_ungroups_and_groups() {
    let Some(b) = build(LANES, "top") else { return };
    let mut r = rig(Session::default(), None, None);
    r.attach(&b.index);
    let at = r.rect("group:u_lane_*").center();
    r.right_click_at(at);
    r.h.get_by_label("Expand group").click();
    r.settle();
    assert!(r.lanes().expanded);
    assert!(!r.label("Expand group"), "the menu closes");

    // a click elsewhere closes it unused
    let at = r.rect("u_x").center();
    r.right_click_at(at);
    assert!(r.label("Group selected blocks"));
    r.click_at(
        pos2(r.app().info_rect.unwrap().left() - 25.0, 80.0),
        Modifiers::NONE,
    );
    assert!(!r.label("Group selected blocks"));

    // group from the menu
    r.click_at(r.rect("u_x").center(), Modifiers::NONE);
    r.click_at(r.rect("u_z").center(), ctrl());
    r.right_click_at(r.rect("u_z").center());
    r.h.get_by_label("Group selected blocks").click();
    r.settle();
    assert!(r.app().find_group("user:group").is_some());

    // ungroup from the menu (the new group is selected: its card offers it too)
    r.key(Key::Escape, Modifiers::NONE);
    assert!(r.app().selected_group().is_none());
    let at = r.rect("group:user:group").center();
    r.right_click_at(at);
    r.h.get_by_label("Ungroup").click();
    r.settle();
    assert!(r.app().find_group("user:group").is_none());
}

#[test]
fn the_tree_shows_group_nodes_and_search_reveals_members() {
    let Some(b) = build(LANES, "top") else { return };
    let mut r = rig(Session::default(), None, None);
    r.attach(&b.index);
    // a group node, collapsed: its members are not listed
    assert!(r.label("group u_lane_*"));
    assert_eq!(r.tree_rows("u_lane_3"), 0);
    assert_eq!(r.tree_rows("u_x"), 1, "singles stay plain rows");
    r.h.get_by_label("toggle group u_lane_*").click();
    r.settle();
    assert_eq!(r.tree_rows("u_lane_3"), 1, "opened by hand");
    r.h.get_by_label("toggle group u_lane_*").click();
    r.settle();
    assert_eq!(r.tree_rows("u_lane_3"), 0);
    // its group ids are the canvas ones: a click on the node selects the group
    r.h.get_by_label("group u_lane_*").click();
    r.settle();
    assert_eq!(
        r.app().selected_group().map(|g| g.id),
        Some(r.lanes().id),
        "tree and canvas agree"
    );

    // search reveal: the member is selected, its tree node opens, the canvas marks the box
    let member = path_of(&b, "u_lane_3");
    r.app_mut().dispatch(Action::Reveal(member.clone()));
    r.settle();
    assert_eq!(r.app().state.selection(), Some(&member));
    assert!(r.tree_rows("u_lane_3") >= 1, "tree node opened");
    assert!(r.label("u_lane_3 is in group"));
    r.h.get_by_label("Show in group").click();
    r.settle();
    assert!(r.lanes().expanded, "Show expands the group");
    assert!(!r.label("is in group"));
    let id = r.app().find_item("u_lane_3").unwrap();
    assert_ne!(Some(id), r.lanes().box_id);

    // filter: the group stays as a node holding the matching members
    r.app_mut().dispatch(Action::Select(None));
    r.app_mut().dispatch(Action::SetFilter("lane_7".into()));
    r.settle();
    assert!(r.label("group u_lane_*"));
    assert_eq!(r.tree_rows("u_lane_7"), 1);
    assert_eq!(r.tree_rows("u_lane_2"), 0);
    assert_eq!(r.tree_rows("u_x"), 0);

    // the search palette (Ctrl+K) lands on a member of the collapsed group
    r.app_mut().dispatch(Action::SetFilter(String::new()));
    assert!(r.app_mut().toggle_group("u_lane_*"));
    r.settle();
    assert!(!r.lanes().expanded);
    r.app_mut().dispatch(Action::OpenSearch);
    r.app_mut()
        .dispatch(Action::SetSearchQuery("u_lane_5".into()));
    r.settle();
    r.app_mut().dispatch(Action::SearchAccept);
    r.settle();
    assert_eq!(r.app().state.selection(), Some(&path_of(&b, "u_lane_5")));
    assert!(r.label("u_lane_5 is in group"));
    assert_eq!(r.tree_rows("u_lane_5"), 1, "its tree node is open");
}

#[test]
fn conventions_can_switch_auto_groups_off() {
    let Some(b) = build(LANES, "top") else { return };
    let ws = b.dir.path().join("ws.toml");
    std::fs::write(
        &ws,
        "schema_version = 1\n[instance_groups]\nmin_members = 0\n",
    )
    .unwrap();
    let mut r = rig(Session::default(), None, None);
    r.app_mut().set_convention_files(None, Some(ws.clone()));
    r.attach(&b.index);
    assert!(r.app().groups().is_empty());
    assert!(!r.label("group u_lane_*"));
    // a higher threshold than the lanes: still none; a lower one: the group
    std::fs::write(
        &ws,
        "schema_version = 1\n[instance_groups]\nmin_members = 3\n",
    )
    .unwrap();
    r.app_mut().set_convention_files(None, Some(ws.clone()));
    r.settle();
    assert_eq!(r.app().groups().len(), 2, "lanes and the three blocks");
    assert!(r.label("group u_lane_*"), "the tree follows");
}
