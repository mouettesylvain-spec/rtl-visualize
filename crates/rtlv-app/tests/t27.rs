//! T27: the conventions window (ADR-0012). Headless (egui_kittest); scratch files only.
//! Slang-backed tests skip without slang.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{ViewportBuilder, ViewportEvent, ViewportId, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::{App, ConvTab, FormConflict, conventions_viewport, match_lines};
use rtlv_app::canvas::FakeCanvas;
use rtlv_app::editor::{Editor, EditorAction, Layer, RuleDraft, block_of, patch_block};
use rtlv_app::pipeline::{PreviewBundle, PreviewData};
use rtlv_app::state::{Dismissed, Session};
use rtlv_db::Design;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::RuleSpec;

const USER: &str = "# my rules, do not lose this comment
schema_version = 1   # trailing

# about ALPHA
[[bundle]]
name = \"ALPHA\"   # the first
match = '^(?P<pfx>.*?)a_(?P<sig>x|y)$'
# inside the block
min_members = 2
future_key = 7

# about BETA
[[bundle]]
name = \"BETA\"
match = '^(?P<pfx>.*?)b_(?P<sig>x|y)$'
min_members = 2
[bundle.roles]
master = [\"x\"]  # drives
slave = [\"y\"]

# the end
";

const WORKSPACE: &str = "# project rules
schema_version = 1

[[bundle]]
name = \"GAMMA\"
match = '^(?P<pfx>.*?)g_(?P<sig>x|y)$'
";

struct Files {
    _dir: tempfile::TempDir,
    user: PathBuf,
    ws: PathBuf,
}

fn files(user: Option<&str>, ws: Option<&str>) -> Files {
    let dir = tempfile::tempdir().unwrap();
    let u = dir.path().join("cfg/rtlv-conventions.toml");
    let w = dir.path().join("ws/rtlv-conventions.toml");
    for (p, text) in [(&u, user), (&w, ws)] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        if let Some(t) = text {
            std::fs::write(p, t).unwrap();
        }
    }
    Files {
        _dir: dir,
        user: u,
        ws: w,
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn editor(f: &Files) -> Editor {
    Editor::new(Some(f.user.clone()), Some(f.ws.clone()))
}

fn draft(e: &Editor, l: Layer, name: &str) -> RuleDraft {
    e.layer(l)[e.index_of(l, name).unwrap()].clone()
}

fn simple(name: &str) -> RuleDraft {
    RuleDraft {
        name: name.into(),
        pattern: r"^(?P<pfx>.*?)n_(?P<sig>x|y)$".into(),
        group_by: "pfx".into(),
        ..RuleDraft::default()
    }
}

fn rig() -> Harness<'static, App> {
    let app = App::new(Box::new(FakeCanvas::default()), Session::default(), None);
    Harness::builder()
        .with_size(vec2(1400.0, 900.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app)
}

fn opened(f: &Files, tab: ConvTab) -> Harness<'static, App> {
    let mut h = rig();
    h.state_mut()
        .set_convention_files(Some(f.user.clone()), Some(f.ws.clone()));
    h.state_mut().set_conventions_tab(tab);
    h.state_mut().set_editor_open(true);
    h.run_steps(4);
    h
}

fn click(h: &mut Harness<'static, App>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(4);
}

/// Wait past the poll interval of the open window.
fn wait_for_poll(h: &mut Harness<'static, App>) {
    std::thread::sleep(Duration::from_millis(600));
    h.run_steps(4);
}

// ------------------------------------------------------------ format preserving edits

#[test]
fn editing_one_rule_changes_only_its_block_and_keeps_comments_inside_it() {
    let f = files(Some(USER), None);
    let mut e = editor(&f);
    let mut d = draft(&e, Layer::User, "ALPHA");
    d.min_members = 3;
    e.apply(EditorAction::Edit(Layer::User, 0, d)).unwrap();
    assert_eq!(
        read(&f.user),
        USER.replacen(
            "min_members = 2\nfuture_key",
            "min_members = 3\nfuture_key",
            1
        )
    );
    // a rule with a roles sub-table: only the changed list is rewritten
    let mut d = draft(&e, Layer::User, "BETA");
    d.slave = vec!["y".into(), "z".into()];
    let before = read(&f.user);
    e.apply(EditorAction::Edit(Layer::User, 1, d)).unwrap();
    assert_eq!(
        read(&f.user),
        before.replace("slave = [\"y\"]", "slave = [\"y\", \"z\"]")
    );
    // saving what is there writes nothing
    let before = read(&f.user);
    let d = draft(&e, Layer::User, "BETA");
    e.apply(EditorAction::Edit(Layer::User, 1, d)).unwrap();
    assert_eq!(read(&f.user), before);
}

#[test]
fn patching_adds_and_removes_keys() {
    let block = block_of(&simple("N"));
    let mut d = simple("M");
    d.required = vec!["x".into()];
    d.master = vec!["x".into()];
    d.color = "accent-1".into();
    d.pattern = r"^(?P<pfx>.*?)m\d_(?P<sig>x|y)$".into();
    let out = patch_block(&block, &d).unwrap();
    assert!(
        out.contains(r"match = '^(?P<pfx>.*?)m\d_(?P<sig>x|y)$'"),
        "{out}"
    );
    let back = patch_block(&out, &simple("N")).unwrap();
    for gone in ["required", "roles", "color"] {
        assert!(!back.contains(gone), "{back}");
    }
    assert!(back.contains("name = \"N\""), "{back}");
}

#[test]
fn delete_copy_and_move_keep_every_other_byte_and_undo() {
    let f = files(Some(USER), Some(WORKSPACE));
    let mut e = editor(&f);
    // delete
    e.apply(EditorAction::Delete(Layer::User, 0)).unwrap();
    let t = read(&f.user);
    assert!(t.starts_with("# my rules, do not lose this comment\nschema_version = 1   # trailing\n\n# about ALPHA\n"), "{t}");
    assert!(
        t.ends_with(&USER[USER.find("# about BETA").unwrap()..]),
        "{t}"
    );
    assert!(!t.contains("\"ALPHA\""));
    assert_eq!(e.undo().unwrap(), "delete ALPHA from user");
    assert_eq!(read(&f.user), USER);
    // copy takes the block as written; the source stays byte for byte
    let copy = EditorAction::Copy {
        from: Layer::User,
        name: "BETA".into(),
        to: Layer::Workspace,
        replace: false,
    };
    e.apply(copy.clone()).unwrap();
    assert_eq!(read(&f.user), USER);
    let ws = read(&f.ws);
    assert!(ws.starts_with(WORKSPACE), "{ws}");
    assert!(ws.contains("master = [\"x\"]  # drives"), "{ws}");
    // a second copy does not overwrite unless asked to
    let err = e.apply(copy).unwrap_err();
    assert!(err.contains("already has `BETA`"), "{err}");
    e.undo().unwrap();
    assert_eq!(read(&f.ws), WORKSPACE);
    // move, then undo restores both files
    e.apply(EditorAction::Move {
        from: Layer::Workspace,
        name: "GAMMA".into(),
        to: Layer::User,
        replace: false,
    })
    .unwrap();
    assert!(read(&f.user).starts_with(USER.trim_end()));
    assert!(read(&f.user).contains("GAMMA"));
    assert!(!read(&f.ws).contains("GAMMA"));
    assert!(read(&f.ws).starts_with("# project rules\n"));
    e.undo().unwrap();
    assert_eq!(
        (read(&f.user), read(&f.ws)),
        (USER.into(), WORKSPACE.into())
    );
    assert_eq!(e.undo().unwrap_err(), "nothing to undo");
}

#[test]
fn add_rule_and_import_keep_the_file_and_crlf_survives() {
    let crlf = USER.replace('\n', "\r\n");
    let f = files(Some(&crlf), None);
    let mut e = editor(&f);
    let spec = RuleSpec {
        name: "ALPHA".into(),
        pattern: r"^q_(?P<sig>x|y)$".into(),
        group_by: None,
        min_members: 2,
        required: Vec::new(),
        master: Vec::new(),
        slave: Vec::new(),
        color: None,
    };
    // "Create bundle" and accepted suggestions come through here
    assert_eq!(e.add_rule(Layer::User, &spec).unwrap(), "ALPHA_2");
    let t = read(&f.user);
    assert!(t.starts_with(crlf.trim_end()), "{t:?}");
    assert!(!t.replace("\r\n", "").contains('\n'), "{t:?}");
    e.undo().unwrap();
    assert_eq!(read(&f.user), crlf);
    // import merges: same name replaced in place, new rules appended
    let doc = "schema_version = 1\n\n[[bundle]]\nname = \"BETA\"\nmatch = '^(?P<sig>k|l)$'\n\n\
               [[bundle]]\nname = \"NEW\"\nmatch = '^(?P<sig>m|n)$'\n";
    e.apply(EditorAction::Import(Layer::User, doc.into()))
        .unwrap();
    let t = read(&f.user);
    for keep in [
        "# my rules",
        "# about ALPHA",
        "# inside the block",
        "# about BETA",
        "# the end",
        "NEW",
        "(?P<sig>k|l)",
    ] {
        assert!(t.contains(keep), "{keep}: {t}");
    }
    assert_eq!(e.user.len(), 3);
    // into a file that does not exist yet, the document is taken as written
    let text = format!("# shared by a colleague\n{doc}");
    e.apply(EditorAction::Import(Layer::Workspace, text.clone()))
        .unwrap();
    assert_eq!(read(&f.ws), text);
    // undoing the creation removes the file (a backup stays)
    e.undo().unwrap();
    assert!(!f.ws.exists());
    assert_eq!(
        read(&f.ws.with_file_name("rtlv-conventions.toml.bak")),
        text
    );
    let twice = "schema_version = 1\n[[bundle]]\nname=\"D\"\nmatch='^(?P<sig>a|b)$'\n\
                 [[bundle]]\nname=\"D\"\nmatch='^(?P<sig>a|b)$'\n";
    let err = e
        .apply(EditorAction::Import(Layer::Workspace, twice.into()))
        .unwrap_err();
    assert!(err.contains("twice"), "{err}");
    assert!(!f.ws.exists());
}

#[test]
fn undo_and_writes_never_clobber_outside_changes() {
    let f = files(Some(USER), Some(WORKSPACE));
    let mut e = editor(&f);
    e.apply(EditorAction::Delete(Layer::User, 0)).unwrap();
    let theirs = format!("{USER}# added elsewhere\n");
    std::fs::write(&f.user, &theirs).unwrap();
    let err = e.undo().unwrap_err();
    assert!(err.contains("changed since"), "{err}");
    assert_eq!(read(&f.user), theirs);
    // a move whose source changed behind our back writes neither file
    std::fs::write(&f.user, USER).unwrap();
    let err = e
        .apply(EditorAction::Move {
            from: Layer::User,
            name: "ALPHA".into(),
            to: Layer::Workspace,
            replace: false,
        })
        .unwrap_err();
    assert!(err.contains("changed on disk"), "{err}");
    assert_eq!(
        (read(&f.user), read(&f.ws)),
        (USER.into(), WORKSPACE.into())
    );
    // nor one whose source cannot be read
    std::fs::write(&f.user, "[[bundle]\n").unwrap();
    e.reload();
    let err = e
        .apply(EditorAction::Copy {
            from: Layer::Workspace,
            name: "GAMMA".into(),
            to: Layer::User,
            replace: true,
        })
        .unwrap_err();
    assert!(err.contains("read-only"), "{err}");
    assert_eq!(read(&f.user), "[[bundle]\n");
}

#[test]
fn editing_a_file_read_from_the_old_location_writes_the_new_one_and_undo_removes_it() {
    let f = files(None, None);
    let old = f.ws.with_file_name("old.toml");
    std::fs::write(&old, WORKSPACE).unwrap();
    let mut e = Editor::new(None, Some(f.ws.clone()));
    e.workspace_fallback = Some(old.clone());
    e.reload();
    let mut d = draft(&e, Layer::Workspace, "GAMMA");
    d.min_members = 4;
    e.apply(EditorAction::Edit(Layer::Workspace, 0, d)).unwrap();
    assert_eq!(read(&old), WORKSPACE);
    assert!(read(&f.ws).starts_with("# project rules\n"));
    e.undo().unwrap();
    assert!(!f.ws.exists());
    assert_eq!(draft(&e, Layer::Workspace, "GAMMA").min_members, 2);
}

#[test]
fn files_not_written_as_blocks_are_shown_but_not_rewritten() {
    let inline = "schema_version = 1\nbundle = [{ name = \"I\", match = '^(?P<sig>a|b)$' }]\n";
    let f = files(Some(inline), None);
    let mut e = editor(&f);
    assert_eq!(e.user.len(), 1);
    assert!(e.apply(EditorAction::Delete(Layer::User, 0)).is_err());
    assert!(
        e.apply(EditorAction::Add(Layer::User, simple("N")))
            .is_err()
    );
    assert_eq!(read(&f.user), inline);
}

#[test]
fn each_rule_knows_its_source_and_why_it_wins() {
    let ws = "schema_version = 1\n\n[[bundle]]\nname = \"ALPHA\"\nmatch = '^(?P<sig>a|b)$'\n";
    let f = files(Some(USER), Some(ws));
    let e = editor(&f);
    let rows = e.rows();
    let find = |l, n: &str| {
        rows.iter()
            .find(|r| r.layer == l && r.rule.name == n)
            .unwrap()
    };
    let mine = find(Layer::User, "ALPHA");
    let src = e.source(Layer::User, mine.index).describe();
    assert_eq!(src, format!("{}:5", f.user.display()));
    let why = e.status(mine);
    assert!(
        why.contains("Not in effect: the workspace rule `ALPHA` wins"),
        "{why}"
    );
    assert!(why.contains(&format!("{}:3", f.ws.display())), "{why}");
    let why = e.status(find(Layer::Workspace, "ALPHA"));
    assert!(
        why.contains("In effect: it replaces the user rule"),
        "{why}"
    );
    let apb = find(Layer::Preset, "APB");
    assert!(
        e.source(Layer::Preset, apb.index)
            .describe()
            .starts_with("built-in preset apb.toml:")
    );
    assert!(
        e.block_text(Layer::Preset, apb.index)
            .unwrap()
            .starts_with("[[bundle]]")
    );
    assert!(
        e.status(find(Layer::User, "BETA"))
            .contains("no other layer")
    );
}

#[test]
fn match_preview_says_which_rule_gets_the_signals() {
    let bundle = |rule: &str, priority, members: &[&str]| PreviewBundle {
        name: "u".into(),
        kind: rule.into(),
        key: format!("{rule}:u"),
        role: "master".into(),
        members: members.iter().map(|s| s.to_string()).collect(),
        incomplete: false,
        missing: Vec::new(),
        rule: rule.into(),
        priority,
    };
    let data = |b: Vec<PreviewBundle>| PreviewData {
        module: "m".into(),
        bundles: b,
        ..Default::default()
    };
    let alone = data(vec![bundle("R", 0, &["a", "b", "c"])]);
    let applied = data(vec![bundle("R", 1, &["a"]), bundle("W", 2, &["b"])]);
    let l = match_lines("R", Layer::User, true, &alone, &applied).join("\n");
    assert!(l.contains("u: a  b  c"), "{l}");
    assert!(
        l.contains("b: taken by the workspace rule W (its layer is higher)"),
        "{l}"
    );
    assert!(l.contains("c: left unbundled"), "{l}");
    let l = match_lines("R", Layer::User, false, &alone, &applied).join("\n");
    assert!(l.contains("not applied") && !l.contains("taken"), "{l}");
    let l = match_lines("R", Layer::User, true, &data(vec![]), &applied).join("\n");
    assert!(l.contains("Matches no group"), "{l}");
}

// ------------------------------------------------------------ the window

#[test]
fn view_menu_opens_the_window_with_its_tabs() {
    let f = files(Some(USER), Some(WORKSPACE));
    let mut h = rig();
    h.state_mut()
        .set_convention_files(Some(f.user.clone()), Some(f.ws.clone()));
    h.run_steps(2);
    click(&mut h, "View");
    click(&mut h, "Conventions window");
    assert!(h.state().editor_open);
    for t in ConvTab::ALL {
        h.get_by_label(&format!("tab {}", t.label()));
    }
    // workspace tab: only the workspace rules
    h.get_by_label_contains("[workspace] GAMMA");
    assert!(h.query_by_label_contains("[user] ALPHA").is_none());
    assert!(h.query_by_label_contains("[preset] APB").is_none());
    click(&mut h, "tab User");
    h.get_by_label_contains("[user] ALPHA");
    click(&mut h, "tab Presets");
    h.get_by_label_contains("[preset] APB");
    assert!(
        h.query_by_label_contains("edit preset").is_none(),
        "read-only"
    );
    assert!(h.query_by_label("Add rule").is_none(), "no form on presets");
    // pattern, roles and TOML of a selected preset
    h.get_by_label_contains("[preset] APB").click();
    h.run_steps(4);
    h.get_by_label("APB (preset rule)");
    h.get_by_label("pattern");
    h.get_by_label("master out");
    h.get_by_label_contains("source: built-in preset apb.toml:");
    h.get_by_label_contains("[[bundle]]\nname = \"APB\"");
    h.get_by_label("copy selected to workspace");
}

#[test]
fn copy_move_replace_and_delete_through_the_window() {
    let f = files(Some(USER), Some(WORKSPACE));
    let mut h = opened(&f, ConvTab::Presets);
    click(&mut h, "copy APB to workspace");
    assert!(read(&f.ws).starts_with(WORKSPACE));
    assert!(read(&f.ws).contains("name = \"APB\""));
    // again: asks before replacing
    let before = read(&f.ws);
    click(&mut h, "copy APB to workspace");
    h.get_by_label_contains("already has a rule `APB`");
    assert_eq!(read(&f.ws), before);
    click(&mut h, "Cancel");
    assert!(h.query_by_label("Replace it").is_none());
    click(&mut h, "copy APB to workspace");
    click(&mut h, "Replace it");
    assert!(h.query_by_label("Replace it").is_none());
    // move a user rule to the workspace, from its details
    click(&mut h, "tab User");
    h.get_by_label_contains("[user] BETA").click();
    h.run_steps(4);
    h.get_by_label_contains(&format!("source: {}:13", f.user.display()));
    h.get_by_label_contains("In effect");
    click(&mut h, "move selected to workspace");
    assert!(!read(&f.user).contains("\"BETA\""));
    assert!(read(&f.ws).contains("\"BETA\""));
    click(&mut h, "Undo");
    assert_eq!(read(&f.user), USER);
    assert!(!read(&f.ws).contains("\"BETA\""));
    // delete asks first, and only that block goes
    click(&mut h, "delete user BETA");
    assert_eq!(read(&f.user), USER);
    click(&mut h, "confirm delete user BETA");
    let t = read(&f.user);
    assert!(t.contains("# about BETA") && t.contains("# the end"), "{t}");
    assert!(t.starts_with(&USER[..USER.find("[[bundle]]\nname = \"BETA\"").unwrap()]));
    click(&mut h, "Undo");
    assert_eq!(read(&f.user), USER);
}

#[test]
fn create_and_edit_through_the_form() {
    let f = files(Some(USER), None);
    let mut h = opened(&f, ConvTab::Workspace);
    assert_eq!(h.state().form.layer, Layer::Workspace, "follows the tab");
    h.state_mut().form.name = "NEW".into();
    h.state_mut().form.pattern = r"^(?P<sig>a|b)$".into();
    h.run_steps(4);
    click(&mut h, "Add rule");
    assert!(read(&f.ws).contains("name = \"NEW\""));
    assert!(h.state().form.name.is_empty(), "form cleared after saving");
    click(&mut h, "tab User");
    click(&mut h, "edit user ALPHA");
    h.state_mut().form.min_members = 4;
    h.run_steps(4);
    click(&mut h, "Update rule");
    assert_eq!(
        read(&f.user),
        USER.replacen(
            "min_members = 2\nfuture_key",
            "min_members = 4\nfuture_key",
            1
        )
    );
    // saving to the other layer copies the block, comments and all
    click(&mut h, "edit user ALPHA");
    h.state_mut().form.layer = Layer::Workspace;
    h.run_steps(4);
    click(&mut h, "Copy to workspace");
    assert!(
        read(&f.ws).contains("# inside the block"),
        "{}",
        read(&f.ws)
    );
}

#[test]
fn raw_tab_shows_the_file_and_its_errors_with_file_and_line() {
    let broken = "# keep\nschema_version = 1\n[[bundle]]\nname = \"x\"\nmatch = \"(\"\n";
    let f = files(Some(broken), Some(WORKSPACE));
    let mut h = opened(&f, ConvTab::User);
    click(&mut h, "raw user file");
    assert_eq!(h.state().conventions_tab(), ConvTab::Raw);
    let at = format!("{}:5: invalid regex", f.user.display());
    assert!(h.query_all_by_label_contains(&at).count() >= 1, "{at}");
    h.get_by_label_contains("   3  [[bundle]]");
    click(&mut h, "workspace file");
    h.get_by_label_contains("   1  # project rules");
    assert!(h.query_by_label_contains("   3  [[bundle]]").is_none());
    assert_eq!(read(&f.user), broken);
}

#[test]
fn outside_changes_reload_and_a_clean_form_follows() {
    let f = files(Some(USER), None);
    let mut h = opened(&f, ConvTab::User);
    click(&mut h, "edit user ALPHA");
    std::fs::write(&f.user, USER.replace("a_(?P", "z_(?P")).unwrap();
    wait_for_poll(&mut h);
    assert!(h.state().editor.user[0].pattern.contains("z_"));
    assert!(h.state().form.pattern.contains("z_"));
    assert_eq!(h.state().form_conflict(), None);
    // another rule changing is no conflict, even with unsaved edits
    h.state_mut().form.min_members = 9;
    std::fs::write(&f.user, USER.replace("b_(?P", "c_(?P")).unwrap();
    std::fs::write(&f.user, read(&f.user).replace("a_(?P", "z_(?P")).unwrap();
    wait_for_poll(&mut h);
    assert!(h.state().editor.user[1].pattern.contains("c_"));
    assert_eq!(h.state().form_conflict(), None);
    assert_eq!(h.state().form.min_members, 9);
}

#[test]
fn a_dirty_form_asks_before_losing_either_side() {
    let f = files(Some(USER), None);
    let mut h = opened(&f, ConvTab::User);
    click(&mut h, "edit user ALPHA");
    h.state_mut().form.min_members = 9;
    h.run_steps(2);
    let theirs = USER.replace("a_(?P", "z_(?P");
    std::fs::write(&f.user, &theirs).unwrap();
    wait_for_poll(&mut h);
    assert_eq!(h.state().form_conflict(), Some(FormConflict::Changed));
    h.get_by_label_contains("Conflict: the user rule `ALPHA` changed");
    // saving waits for the answer
    h.get_by_label("Update rule").click();
    h.run_steps(4);
    assert_eq!(read(&f.user), theirs);
    // keep mine, then save: the form wins, the rest of the file is theirs
    click(&mut h, "Keep my edits");
    assert_eq!(h.state().form_conflict(), None);
    assert_eq!(h.state().form.min_members, 9);
    click(&mut h, "Update rule");
    let t = read(&f.user);
    assert!(t.contains("a_(?P") && t.contains("min_members = 9"), "{t}");
    assert!(t.contains("# inside the block"));
    // take theirs
    click(&mut h, "edit user ALPHA");
    h.state_mut().form.min_members = 5;
    h.run_steps(2);
    std::fs::write(&f.user, &theirs).unwrap();
    wait_for_poll(&mut h);
    click(&mut h, "Load the file's version");
    assert_eq!(h.state().form.min_members, 2);
    assert!(h.state().form.pattern.contains("z_"));
    // removed outside: keeping makes it a new rule
    h.state_mut().form.min_members = 6;
    h.run_steps(2);
    let gone = "schema_version = 1\n";
    std::fs::write(&f.user, gone).unwrap();
    wait_for_poll(&mut h);
    assert_eq!(h.state().form_conflict(), Some(FormConflict::Removed));
    click(&mut h, "Keep my edits");
    assert_eq!(h.state().form.editing, None);
    assert_eq!(read(&f.user), gone);
    click(&mut h, "Add rule");
    assert!(read(&f.user).contains("min_members = 6"));
}

#[test]
fn a_save_racing_an_outside_change_is_refused_then_asks() {
    let f = files(Some(USER), None);
    let mut h = opened(&f, ConvTab::User);
    click(&mut h, "edit user ALPHA");
    h.state_mut().form.min_members = 9;
    h.run_steps(2);
    let theirs = USER.replace("a_(?P", "z_(?P");
    std::fs::write(&f.user, &theirs).unwrap();
    let d = h.state().form.draft();
    assert!(
        h.state_mut()
            .editor_action(EditorAction::Edit(Layer::User, 0, d))
            .is_err()
    );
    assert_eq!(read(&f.user), theirs);
    assert_eq!(h.state().form_conflict(), Some(FormConflict::Changed));
    // racing a half-typed file: refused, and the form keeps its edits for when it is fixed
    h.state_mut().resolve_conflict(true);
    std::fs::write(&f.user, "[[bundle]\n").unwrap();
    let d = h.state().form.draft();
    assert!(
        h.state_mut()
            .editor_action(EditorAction::Edit(Layer::User, 0, d))
            .is_err()
    );
    assert_eq!(read(&f.user), "[[bundle]\n");
    assert_eq!(h.state().form.min_members, 9);
    assert_eq!(h.state().form_conflict(), None);
    std::fs::write(&f.user, USER).unwrap();
    wait_for_poll(&mut h);
    assert_eq!(h.state().form_conflict(), Some(FormConflict::Changed));
}

#[test]
fn a_delete_question_is_withdrawn_when_the_rule_changes() {
    let f = files(Some(USER), None);
    let mut h = opened(&f, ConvTab::User);
    click(&mut h, "delete user ALPHA");
    h.get_by_label("confirm delete user ALPHA");
    std::fs::write(&f.user, USER.replace("a_(?P", "z_(?P")).unwrap();
    wait_for_poll(&mut h);
    assert!(h.query_by_label("confirm delete user ALPHA").is_none());
}

#[test]
fn dismissed_suggestions_are_listed_and_restored() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("session.json");
    let mut s = Session::default();
    s.dismissed.insert("fp-one".into());
    s.dismissed.insert("fp-old-session".into());
    s.dismissed_info.insert(
        "fp-one".into(),
        Dismissed {
            module: "prod".into(),
            name: "foo".into(),
            signals: vec!["foo_a".into(), "foo_b".into()],
        },
    );
    let app = App::new(Box::new(FakeCanvas::default()), s, Some(path.clone()));
    let mut h = Harness::builder()
        .with_size(vec2(1400.0, 900.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    h.state_mut().set_conventions_tab(ConvTab::Dismissed);
    h.state_mut().set_editor_open(true);
    h.run_steps(4);
    h.get_by_label("foo in module prod");
    h.get_by_label("foo_a  foo_b");
    h.get_by_label_contains("dismissed before details were recorded");
    click(&mut h, "restore foo in module prod");
    assert!(!h.state().state.session.dismissed.contains("fp-one"));
    let saved = Session::load(&path).0;
    assert_eq!(saved.dismissed.len(), 1);
    assert!(saved.dismissed_info.is_empty());
    click(&mut h, "Restore all");
    assert!(h.state().state.session.dismissed.is_empty());
    h.get_by_label("Nothing has been dismissed.");
}

// ------------------------------------------------------------ a window of its own

#[derive(Default)]
struct Native {
    shown: Vec<(ViewportId, ViewportBuilder)>,
    close: bool,
    keys: Vec<egui::Event>,
}

#[test]
fn where_the_backend_has_windows_it_gets_one_of_its_own() {
    let seen: Arc<Mutex<Native>> = Arc::default();
    let s = seen.clone();
    // a stand-in for the windowing backend: runs the window's pass on its own viewport
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let mut n = s.lock().unwrap();
        n.shown.push((viewport.ids.this, viewport.builder.clone()));
        let mut input = egui::RawInput {
            viewport_id: viewport.ids.this,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(980.0, 720.0),
            )),
            ..Default::default()
        };
        let mut info = egui::ViewportInfo::default();
        if std::mem::take(&mut n.close) {
            info.events.push(ViewportEvent::Close);
        }
        input.viewports.insert(viewport.ids.this, info);
        input.events = std::mem::take(&mut n.keys);
        drop(n);
        let _ = ctx.run(input, |c| (viewport.viewport_ui_cb)(c));
    });
    let f = files(Some(USER), None);
    let mut h = rig();
    h.ctx.set_embed_viewports(false);
    h.state_mut().custom_frame = true;
    h.state_mut()
        .set_convention_files(Some(f.user.clone()), Some(f.ws.clone()));
    h.state_mut().set_editor_open(true);
    h.run_steps(3);
    {
        let n = seen.lock().unwrap();
        let (id, b) = n.shown.last().expect("a viewport of its own");
        assert_eq!(*id, conventions_viewport());
        assert_eq!(b.title.as_deref(), Some("rtlv conventions"));
        assert_eq!(
            b.decorations,
            Some(false),
            "our own frame, as the main window"
        );
    }
    assert!(h.state().editor_open);
    // nothing of it is drawn inside the main window
    assert!(h.query_by_label("tab Presets").is_none());
    seen.lock().unwrap().close = true;
    h.run_steps(2);
    assert!(!h.state().editor_open, "its close button closes it");
    let count = seen.lock().unwrap().shown.len();
    h.run_steps(2);
    assert_eq!(seen.lock().unwrap().shown.len(), count);
    // its own keyboard: Ctrl+Z takes back the latest change, Esc closes
    let press = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    h.state_mut().set_editor_open(true);
    h.state_mut()
        .editor_action(EditorAction::Delete(Layer::User, 0))
        .unwrap();
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    seen.lock().unwrap().keys = vec![press(egui::Key::Z, ctrl)];
    h.run_steps(2);
    assert_eq!(read(&f.user), USER);
    seen.lock().unwrap().keys = vec![press(egui::Key::Escape, Default::default())];
    h.run_steps(2);
    assert!(!h.state().editor_open);
    // the system frame elsewhere
    h.state_mut().custom_frame = false;
    h.state_mut().set_editor_open(true);
    h.run_steps(2);
    assert_eq!(
        seen.lock().unwrap().shown.last().unwrap().1.decorations,
        Some(true)
    );
}

// ------------------------------------------------------------ with a design

const PAIR: &str = r#"
module prod (input logic clk_i, output logic foo_alpha, output logic foo_beta,
             output logic foo_gamma, output logic foo_delta, output logic other);
  assign foo_alpha = clk_i;
  assign foo_beta = clk_i;
  assign foo_gamma = clk_i;
  assign foo_delta = clk_i;
  assign other = clk_i;
endmodule
module pair (input logic clk_i, output logic o);
  logic a, b, c, d;
  prod u_prod (.clk_i, .foo_alpha(a), .foo_beta(b), .foo_gamma(c), .foo_delta(d), .other(o));
endmodule
"#;

#[test]
fn preview_matches_follow_the_current_module_and_suggestions_round_trip() {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.sv");
    std::fs::write(&file, PAIR).unwrap();
    let out = build_design(
        &SlangConfig {
            files: vec![file],
            top: Some("pair".into()),
            ..Default::default()
        },
        &dir.path().join("db"),
    )
    .unwrap();
    let ws_text = "# kept\nschema_version = 1\n\n[[bundle]]\nname = \"FOO\"\n\
                   match = '^(?P<pfx>.*?)foo_(?P<sig>alpha|beta)$'\n";
    let user_text = "schema_version = 1\n\n[[bundle]]\nname = \"WIDE\"\n\
                     match = '^(?P<pfx>.*?)foo_(?P<sig>alpha|beta|gamma|delta)$'\n";
    let f = files(Some(user_text), Some(ws_text));
    let mut h = rig();
    h.state_mut()
        .set_convention_files(Some(f.user.clone()), Some(f.ws.clone()));
    let design = Arc::new(Design::open(&out.index_path).unwrap());
    let ctx = h.ctx.clone();
    h.state_mut().attach_design(&ctx, design);
    let settle = |h: &mut Harness<'static, App>| {
        for _ in 0..5 {
            h.run_steps(2);
            h.state_mut().settle(Duration::from_secs(10));
        }
        h.run_steps(2);
    };
    settle(&mut h);
    h.get_by_label("u_prod").click();
    settle(&mut h);
    h.state_mut().set_conventions_tab(ConvTab::User);
    h.state_mut().select_rule(Layer::User, "WIDE");
    h.state_mut().set_editor_open(true);
    settle(&mut h);
    h.get_by_label("On module prod:");
    h.get_by_label_contains(
        "foo_alpha  foo_beta: taken by the workspace rule FOO (its layer is higher)",
    );
    // removing the winner updates the matches
    h.state_mut()
        .editor_action(EditorAction::Delete(Layer::Workspace, 0))
        .unwrap();
    settle(&mut h);
    h.get_by_label("It gets every signal shown.");
    h.state_mut()
        .editor_action(EditorAction::Delete(Layer::User, 0))
        .unwrap();
    settle(&mut h);
    // a suggestion: dismissed with its details, restored from the window, accepted into the file
    let first = h.state().suggestion_rows()[0].suggestion.clone();
    h.state_mut().dismiss_suggestion(&first.fingerprint);
    settle(&mut h);
    let info = h.state().state.session.dismissed_info[&first.fingerprint].clone();
    assert_eq!((info.module.as_str(), info.signals.len()), ("prod", 4));
    h.state_mut().set_conventions_tab(ConvTab::Dismissed);
    settle(&mut h);
    h.get_by_label(&format!("restore {} in module prod", first.name))
        .click();
    settle(&mut h);
    assert!(h.state().state.session.dismissed.is_empty());
    let before = read(&f.ws);
    let path = h.state().info_path();
    h.state_mut()
        .accept_suggestion(&(path, first.fingerprint.clone()), Layer::Workspace);
    settle(&mut h);
    let after = read(&f.ws);
    assert!(
        after.starts_with(before.trim_end()) && after.contains("# kept"),
        "{after}"
    );
    h.state_mut().undo_conventions();
    assert_eq!(read(&f.ws), before);
}

#[test]
fn scripted_runs_can_drive_the_window() {
    use rtlv_app::drive::{Step, parse_script};
    let s = parse_script(
        "editor;convtab=raw;convselect=preset:APB;convedit=user:A;convmin=3;convresolve=mine;\
         convcopy=preset:APB:user;convmove=user:APB:workspace;convundo;embed=on;copyfile=a,b",
    )
    .unwrap();
    assert!(s.contains(&Step::ConvTab(ConvTab::Raw)));
    assert!(s.contains(&Step::ConvMove(Layer::User, "APB".into(), Layer::Workspace)));
    assert!(parse_script("convcopy=preset:APB:preset").is_err());
}
