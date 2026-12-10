//! Instance groups (ADR-0015): expand / collapse (chevron, double-click, Enter, scripted
//! `group=`), group the selected blocks and ungroup (selection bar, context menu, Ctrl+G /
//! Ctrl+Shift+G, scripted `groupsel=`), the group card of the info panel, the "Show" chip of a
//! member hidden in a collapsed group and the group nodes of the hierarchy tree.
//!
//! Expanded groups live in the session (`groups_expanded`); user groups and dismissals in the
//! project file through the arrangement (undo and "Reset layout" cover them).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::{
    Align2, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    WidgetType, pos2, vec2,
};
use rtlv_db::InstId;
use rtlv_render::Id;
use rtlv_scene::{GroupView, ModuleScene};

use super::{App, Cmd, Out};
use crate::canvas::CanvasBackend;
use crate::pipeline::{ChildRow, Req, TreeGroup};
use crate::state::{Action, NodePath};
use crate::theme::color;
use crate::widgets::{
    Icon, card, chip, clipped_text, dim, elide, floating, paint_icon, primary_button, row, strong,
};

use super::panels::{INDENT, ROW_H};

/// Something to bring into view once the scene showing it arrives.
#[derive(Clone, Debug, PartialEq)]
enum Fly {
    Group(String),
    Member(InstId),
}

#[derive(Default)]
pub(super) struct GroupUi {
    /// Selected group (id) of the focus module.
    selected: Option<(NodePath, String)>,
    /// Tree group nodes opened or closed by hand: `(parent path, group id) -> open`.
    tree_open: HashMap<(NodePath, String), bool>,
    /// Open context menu: where, and on what.
    menu: Option<(Pos2, Option<Id>)>,
    fly: Option<(NodePath, Fly)>,
}

/// A group command issued while drawing.
#[derive(Clone, Debug)]
pub(super) enum GroupCmd {
    /// Expand / collapse this group of the focus module.
    Toggle(String),
    Ungroup(String),
    /// Group the selected blocks.
    GroupSelected,
    /// Expand the group hiding the selected instance and go to it.
    ShowMember,
    /// Tree: open / close a group node.
    TreeOpen(NodePath, String, bool),
    /// Tree: select a group of the module at the path (shown if needed).
    Select(NodePath, String),
    Deselect,
    CloseMenu,
}

impl App {
    // ------------------------------------------------------------ queries

    /// Groups of the module on screen (RTL view).
    pub fn groups(&self) -> Vec<GroupView> {
        if self.testbench_shown() {
            return Vec::new();
        }
        self.cache
            .scene
            .as_ref()
            .map(|(_, sc)| sc.groups())
            .unwrap_or_default()
    }

    /// A group of the module on screen by id, label, or a unique part of its label.
    pub fn find_group(&self, what: &str) -> Option<GroupView> {
        let all = self.groups();
        if let Some(g) = all.iter().find(|g| g.id == what || g.label == what) {
            return Some(g.clone());
        }
        let mut part = all.iter().filter(|g| g.label.contains(what));
        match (part.next(), part.next()) {
            (Some(g), None) => Some(g.clone()),
            _ => None,
        }
    }

    /// The selected group of the module on screen.
    pub fn selected_group(&self) -> Option<GroupView> {
        let (p, id) = self.group_ui.selected.as_ref()?;
        // selecting an instance ends the group's selection
        if p != self.state.focus() || self.state.selection().is_some() {
            return None;
        }
        self.groups().into_iter().find(|g| g.id == *id)
    }

    pub(super) fn selected_group_item(&self) -> Option<Id> {
        self.selected_group().and_then(|g| g.box_id)
    }

    /// Is the group expanded (session state) in module definition `def`?
    pub fn is_group_expanded(&self, def: &str, id: &str) -> bool {
        self.state
            .session
            .groups_expanded
            .get(def)
            .is_some_and(|s| s.contains(id))
    }

    fn focus_def(&self) -> Option<String> {
        if self.testbench_shown() {
            return None;
        }
        Some(self.current_scene()?.1.def_name().to_owned())
    }

    // ------------------------------------------------------------ actions

    /// Expand or collapse a group of the module on screen by id or label (scripted
    /// `group=`); `false` if there is no such group.
    pub fn toggle_group(&mut self, what: &str) -> bool {
        match self.find_group(what) {
            Some(g) => {
                self.toggle_group_id(&g.id);
                true
            }
            None => false,
        }
    }

    fn toggle_group_id(&mut self, id: &str) {
        let Some(def) = self.focus_def() else {
            return;
        };
        let opening = !self.is_group_expanded(&def, id);
        if opening {
            self.group_ui.fly = Some((self.state.focus().clone(), Fly::Group(id.to_owned())));
        }
        self.dispatch(Action::SetGroupExpanded {
            def,
            id: id.to_owned(),
            open: None,
        });
    }

    /// Make a user group of these instances of the module on screen (scripted `groupsel=`,
    /// the "Group" button). Returns its id.
    pub fn group_instances(&mut self, names: &[String], name: Option<&str>) -> Option<String> {
        let def = self.focus_def()?;
        if names.is_empty() {
            return None;
        }
        let before = self.layout.arrangement.clone();
        let mut prefs = before.group_prefs(&def).cloned().unwrap_or_default();
        let name = name
            .map(str::to_owned)
            .unwrap_or_else(|| prefs.unused_name("group"));
        let id = prefs.add_user_group(&name, names);
        self.layout.arrangement.set_group_prefs(&def, prefs);
        self.remember(before);
        self.clear_signal_selection();
        self.dispatch(Action::Select(None));
        self.group_ui.selected = Some((self.state.focus().clone(), id.clone()));
        self.notice = Some(format!("grouped {} blocks as `{name}`", names.len()));
        self.commit_layout();
        Some(id)
    }

    /// Group the selected blocks (at least two instances).
    pub fn group_selected(&mut self) -> Option<String> {
        let names = self.picked_block_names();
        if names.len() < 2 {
            self.notice = Some("select at least two blocks to group (Ctrl/Shift-click)".into());
            return None;
        }
        self.group_instances(&names, None)
    }

    /// Ungroup a group of the module on screen: a user group is deleted, an auto group is
    /// dismissed (remembered in the project file).
    pub fn ungroup(&mut self, id: &str) -> bool {
        let Some(def) = self.focus_def() else {
            return false;
        };
        if !self.groups().iter().any(|g| g.id == id) {
            return false;
        }
        let before = self.layout.arrangement.clone();
        let mut prefs = before.group_prefs(&def).cloned().unwrap_or_default();
        prefs.ungroup(id);
        self.layout.arrangement.set_group_prefs(&def, prefs);
        self.remember(before);
        // collapsed again should it come back (undo)
        let s = &mut self.state.session;
        if let Some(set) = s.groups_expanded.get_mut(&def) {
            set.remove(id);
            if set.is_empty() {
                s.groups_expanded.remove(&def);
            }
            let open = s.groups_expanded.clone();
            self.send(Req::Groups(open));
            self.save_session();
        }
        if self.group_ui.selected.as_ref().is_some_and(|s| s.1 == id) {
            self.group_ui.selected = None;
        }
        self.commit_layout();
        true
    }

    /// The expanded groups changed: tell the worker and draw again.
    pub(super) fn push_groups(&mut self) {
        self.view_epoch += 1;
        let open = self.state.session.groups_expanded.clone();
        self.send(Req::Groups(open));
        if self.service.is_some() && self.cache.scene.is_some() {
            let f = self.state.focus().clone();
            self.send(Req::Scene(f));
        }
    }

    /// Ask again for every child list shown (groups follow conventions and arrangement).
    pub(super) fn refresh_children(&mut self) {
        let paths: Vec<NodePath> = self.cache.children.keys().cloned().collect();
        for p in paths {
            self.cache.requested_children.insert(p.clone());
            self.send(Req::Children(p));
        }
    }

    pub(super) fn group_cmd(&mut self, c: GroupCmd) {
        match c {
            GroupCmd::Toggle(id) => self.toggle_group_id(&id),
            GroupCmd::Ungroup(id) => {
                self.ungroup(&id);
            }
            GroupCmd::GroupSelected => {
                self.group_selected();
            }
            GroupCmd::ShowMember => self.show_member(),
            GroupCmd::TreeOpen(p, id, open) => {
                self.group_ui.tree_open.insert((p, id), open);
            }
            GroupCmd::Select(p, id) => {
                if *self.state.focus() != p {
                    self.dispatch(Action::Dive(p.clone()));
                } else {
                    self.dispatch(Action::Select(None));
                }
                self.group_ui.selected = Some((p.clone(), id.clone()));
                self.group_ui.fly = Some((p, Fly::Group(id)));
                self.try_group_fly();
                self.sync_canvas_selection();
            }
            GroupCmd::Deselect => {
                self.group_ui.selected = None;
                self.sync_canvas_selection();
            }
            GroupCmd::CloseMenu => {}
        }
        self.group_ui.menu = None;
    }

    /// The selected instance, when a collapsed group hides it: `(member, group id)`.
    fn hidden_selection(&self) -> Option<(InstId, String)> {
        let sel = self.state.selection()?;
        let (fp, sc) = self.cache.scene.as_ref()?;
        if sel.len() != fp.len() + 1 || sel[..fp.len()] != fp[..] {
            return None;
        }
        let inst = InstId(*sel.last()?);
        sc.reveal(inst).map(|g| (inst, g))
    }

    /// Expand the group hiding the selected instance ("Show"), then go to the member.
    pub fn show_member(&mut self) {
        let Some((inst, id)) = self.hidden_selection() else {
            return;
        };
        let Some(def) = self.focus_def() else {
            return;
        };
        self.group_ui.fly = Some((self.state.focus().clone(), Fly::Member(inst)));
        self.dispatch(Action::SetGroupExpanded {
            def,
            id,
            open: Some(true),
        });
    }

    /// Bring the pending group or member into view once its scene is on screen.
    pub(super) fn try_group_fly(&mut self) {
        let Some((p, fly)) = self.group_ui.fly.clone() else {
            return;
        };
        let Some((fp, sc)) = self.cache.scene.clone() else {
            return;
        };
        if fp != p {
            return;
        }
        match &fly {
            Fly::Group(g) => {
                let Some(v) = sc.groups().into_iter().find(|v| v.id == *g) else {
                    self.group_ui.fly = None;
                    return;
                };
                // wait for the scene that draws it as asked
                if v.expanded != self.is_group_expanded(sc.def_name(), g) {
                    return;
                }
                self.group_ui.fly = None;
                if v.expanded {
                    // the first members at a readable zoom (the whole grid rarely is)
                    if let Some(id) = v.insts.first().and_then(|i| sc.ids.inst_id(*i)) {
                        self.canvas.reveal(id);
                    }
                } else if let Some(id) = v.box_id {
                    self.canvas.reveal(id);
                }
            }
            Fly::Member(i) => {
                if sc.reveal(*i).is_some() {
                    return;
                }
                self.group_ui.fly = None;
                if let Some(id) = sc.ids.inst_id(*i) {
                    self.canvas.reveal(id);
                }
            }
        }
    }

    // ------------------------------------------------------------ canvas events

    /// A click on a group's box, frame or chevron: `true` if handled.
    pub(super) fn group_click(&mut self, sc: &Arc<ModuleScene>, id: Id, double: bool) -> bool {
        let Some(hit) = sc.group_hit(id) else {
            if !double {
                self.group_ui.selected = None;
            }
            return false;
        };
        if hit.chevron {
            // the first click of a double click has already flipped it
            if !double {
                self.toggle_group_id(&hit.id);
            }
        } else if double {
            self.toggle_group_id(&hit.id);
        } else {
            self.dispatch(Action::Select(None));
            self.group_ui.selected = Some((self.state.focus().clone(), hit.id));
            self.sync_canvas_selection();
        }
        true
    }

    pub(super) fn open_group_menu(&mut self, id: Option<Id>, at: Pos2) {
        self.group_ui.menu = Some((at, id));
    }

    pub(super) fn deselect_group(&mut self) {
        self.group_ui.selected = None;
        self.group_ui.menu = None;
    }

    pub(super) fn group_menu_open(&self) -> bool {
        self.group_ui.menu.is_some()
    }

    /// Keyboard: Enter on a selected group flips it; Ctrl+G groups the selected blocks;
    /// Ctrl+Shift+G ungroups the selected group.
    pub(super) fn group_keys(&self, i: &mut egui::InputState, out: &mut Out) -> bool {
        let selected = self.selected_group().map(|g| g.id);
        let mut used = false;
        let ctrl_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        if let Some(id) = &selected
            && (i.consume_key(ctrl_shift, egui::Key::G)
                || i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::G))
        {
            out.cmds.push(Cmd::Group(GroupCmd::Ungroup(id.clone())));
            used = true;
        }
        if i.consume_key(egui::Modifiers::COMMAND, egui::Key::G)
            || i.consume_key(egui::Modifiers::CTRL, egui::Key::G)
        {
            out.cmds.push(Cmd::Group(GroupCmd::GroupSelected));
            used = true;
        }
        if let Some(id) = selected
            && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
        {
            out.cmds.push(Cmd::Group(GroupCmd::Toggle(id)));
            used = true;
        }
        used
    }

    // ------------------------------------------------------------ drawing

    /// Floating bar while blocks are selected: group them.
    pub(super) fn block_bar(&self, ui: &Ui, area: Rect, out: &mut Out) {
        if !self.picked.has_blocks() {
            return;
        }
        let names = self.picked_block_names();
        if names.is_empty() {
            return;
        }
        let t = &self.theme;
        let lift = if self.selected_signals().is_empty() {
            64.0
        } else {
            124.0
        };
        let at = area.center_bottom() - vec2(0.0, lift);
        floating(ui.ctx(), t, "block_bar", at, Align2::CENTER_BOTTOM, |ui| {
            ui.horizontal(|ui| {
                let n = names.len();
                let s = if n == 1 { "block" } else { "blocks" };
                ui.label(strong(ui, format!("{n} {s} selected"), 13.0))
                    .on_hover_text(names.join("\n"));
                if primary_button(ui, t, "Group", n >= 2)
                    .on_hover_text("Make a collapsible group of them (Ctrl+G)")
                    .on_disabled_hover_text("select at least two blocks")
                    .clicked()
                {
                    out.cmds.push(Cmd::Group(GroupCmd::GroupSelected));
                }
                if ui.button("Clear selection").clicked() {
                    out.cmds.push(Cmd::ClearSelection);
                }
            });
        });
    }

    /// "`name` is in group `label`  [Show]" while the selection hides in a collapsed group.
    pub(super) fn member_chip(&self, ui: &Ui, area: Rect, out: &mut Out) {
        let Some((_, gid)) = self.hidden_selection() else {
            return;
        };
        let Some(g) = self.groups().into_iter().find(|g| g.id == gid) else {
            return;
        };
        let name = self
            .state
            .selection()
            .map(|p| self.node_name(p))
            .unwrap_or_default();
        let t = &self.theme;
        let pos = area.center_top() + vec2(0.0, 56.0);
        floating(ui.ctx(), t, "member_chip", pos, Align2::CENTER_TOP, |ui| {
            ui.horizontal(|ui| {
                let text = format!(
                    "{} is in group {} ×{}",
                    elide(&name, 40),
                    elide(&g.label, 40),
                    g.insts.len()
                );
                ui.add(egui::Label::new(strong(ui, text, 13.0)).extend());
                let r = primary_button(ui, t, "Show", true)
                    .on_hover_text("Expand the group and go to the instance");
                r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Show in group"));
                if r.clicked() {
                    out.cmds.push(Cmd::Group(GroupCmd::ShowMember));
                }
            });
        });
    }

    /// The context menu of the canvas.
    pub(super) fn group_menu(&self, ctx: &egui::Context, out: &mut Out) {
        let Some((at, item)) = self.group_ui.menu else {
            return;
        };
        let Some((_, sc)) = self.cache.scene.as_ref() else {
            out.cmds.push(Cmd::Group(GroupCmd::CloseMenu));
            return;
        };
        let hit = item.and_then(|id| sc.group_hit(id));
        let names = self.picked_block_names();
        let t = &self.theme;
        let r = egui::Area::new(egui::Id::new("group_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(180.0);
                    if let Some(h) = &hit {
                        let label = sc.groups().get(h.index).map(|g| g.label.clone());
                        if let Some(l) = label {
                            ui.label(RichText::new(elide(&l, 40)).size(12.0).color(dim(t)));
                        }
                        let what = if h.expanded {
                            "Collapse group"
                        } else {
                            "Expand group"
                        };
                        if ui.button(what).clicked() {
                            out.cmds.push(Cmd::Group(GroupCmd::Toggle(h.id.clone())));
                        }
                        if ui
                            .button("Ungroup")
                            .on_hover_text("Show the blocks one by one (Ctrl+Shift+G)")
                            .clicked()
                        {
                            out.cmds.push(Cmd::Group(GroupCmd::Ungroup(h.id.clone())));
                        }
                    }
                    let n = names.len();
                    let r = ui
                        .add_enabled(n >= 2, egui::Button::new(format!("Group {n} blocks")))
                        .on_hover_text("Ctrl+G")
                        .on_disabled_hover_text("Ctrl/Shift-click blocks to select them");
                    r.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, n >= 2, "Group selected blocks")
                    });
                    if r.clicked() {
                        out.cmds.push(Cmd::Group(GroupCmd::GroupSelected));
                    }
                });
            });
        let away = ctx.input(|i| i.pointer.any_pressed() || i.key_pressed(egui::Key::Escape))
            && !r.response.contains_pointer();
        if away {
            out.cmds.push(Cmd::Group(GroupCmd::CloseMenu));
        }
    }

    /// The info panel's card for the selected group: `true` if drawn.
    pub(super) fn group_card(&self, ui: &mut Ui, out: &mut Out) -> bool {
        let Some(g) = self.selected_group() else {
            return false;
        };
        let t = &self.theme;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.add(egui::Label::new(strong(ui, elide(&g.label, 60), 19.0)).wrap());
                ui.horizontal_wrapped(|ui| {
                    let kind = if g.user { "user group" } else { "group" };
                    chip(ui, t, kind, t.accent[0]);
                    let def = if g.def.is_empty() {
                        "mixed".to_owned()
                    } else {
                        elide(&g.def, 26)
                    };
                    chip(ui, t, &format!("×{} {def}", g.insts.len()), t.accent[6])
                        .on_hover_text(&g.def);
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let what = if g.expanded { "Collapse" } else { "Expand" };
                    if primary_button(ui, t, what, true)
                        .on_hover_text("Enter, or double-click the group")
                        .clicked()
                    {
                        out.cmds.push(Cmd::Group(GroupCmd::Toggle(g.id.clone())));
                    }
                    let tip = if g.user {
                        "Delete this group (Ctrl+Shift+G)"
                    } else {
                        "Show these blocks one by one; remembered in the project (Ctrl+Shift+G)"
                    };
                    if ui.button("Ungroup").on_hover_text(tip).clicked() {
                        out.cmds.push(Cmd::Group(GroupCmd::Ungroup(g.id.clone())));
                    }
                });
                ui.add_space(6.0);
                card(ui, t, |ui| {
                    ui.label(RichText::new("Members").size(12.0).color(dim(t)));
                    let fp = self.state.focus().clone();
                    for (inst, name) in g.insts.iter().zip(&g.members) {
                        let mut p = fp.clone();
                        p.push(inst.0);
                        let r = ui.add(
                            egui::Label::new(RichText::new(elide(name, 48)).monospace().size(12.0))
                                .sense(Sense::click()),
                        );
                        if r.clicked() {
                            out.actions.push(Action::Select(Some(p)));
                        }
                    }
                });
            });
        true
    }

    // ------------------------------------------------------------ tree

    /// The tree learns a module's groups once it is drawn (the worker lists them only then):
    /// ask for its children again when they disagree with the scene.
    pub(super) fn groups_to_tree(&mut self, p: &NodePath, sc: &ModuleScene) {
        let Some(Ok(rows)) = self.cache.children.get(p) else {
            return;
        };
        let mut listed: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.group.as_ref().map(|g| g.id.as_str()))
            .collect();
        listed.sort_unstable();
        listed.dedup();
        let drawn = sc.groups();
        let mut ids: Vec<&str> = drawn.iter().map(|g| g.id.as_str()).collect();
        ids.sort_unstable();
        if listed != ids {
            self.cache.requested_children.insert(p.clone());
            self.send(Req::Children(p.clone()));
        }
    }

    /// A newly selected instance shows in its tree group node (opened even if closed by hand).
    pub(super) fn reveal_in_tree(&mut self) {
        let Some(sel) = self.state.selection().cloned() else {
            return;
        };
        // an instance is selected now, not the group
        self.group_ui.selected = None;
        let Some((last, parent)) = sel.split_last() else {
            return;
        };
        let group = self
            .cache
            .children
            .get(parent)
            .and_then(|r| r.as_ref().ok())
            .and_then(|rows| rows.iter().find(|r| r.inst == *last))
            .and_then(|r| r.group.as_ref())
            .map(|g| g.id.clone());
        if let Some(id) = group {
            self.group_ui.tree_open.insert((parent.to_vec(), id), true);
        }
    }

    /// Is the tree node of group `g` below `path` open?
    fn tree_group_open(&self, path: &NodePath, g: &TreeGroup, rows: &[ChildRow]) -> bool {
        if !self.state.filter.is_empty() {
            return g.members.iter().any(|m| {
                rows.iter()
                    .find(|r| r.inst == *m)
                    .is_some_and(|r| self.tree_row_matches(path, r))
            });
        }
        if let Some(open) = self.group_ui.tree_open.get(&(path.clone(), g.id.clone())) {
            return *open;
        }
        // a selected member (search, canvas) shows in its group
        self.state.selection().is_some_and(|s| {
            s.len() == path.len() + 1
                && s[..path.len()] == path[..]
                && g.members.contains(&s[path.len()])
        })
    }

    fn tree_row_matches(&self, path: &NodePath, r: &ChildRow) -> bool {
        let mut c = path.clone();
        c.push(r.inst);
        crate::state::filter_matches(&r.name, &self.state.filter) || self.subtree_matches(&c)
    }

    /// The children of the module at `path`: groups as nodes holding their members.
    pub(super) fn tree_children(
        &self,
        ui: &mut Ui,
        path: &NodePath,
        rows: &[ChildRow],
        depth: usize,
        out: &mut Out,
    ) {
        let mut done: HashSet<&str> = HashSet::new();
        for r in rows {
            let Some(g) = &r.group else {
                let mut c = path.clone();
                c.push(r.inst);
                self.tree_node(ui, &c, depth, out);
                continue;
            };
            if !done.insert(g.id.as_str()) {
                continue;
            }
            let filtering = !self.state.filter.is_empty();
            if filtering
                && !crate::state::filter_matches(&g.label, &self.state.filter)
                && !g.members.iter().any(|m| {
                    rows.iter()
                        .find(|r| r.inst == *m)
                        .is_some_and(|r| self.tree_row_matches(path, r))
                })
            {
                continue;
            }
            let open = self.tree_group_open(path, g, rows);
            self.tree_group_row(ui, path, g, open, depth, out);
            if open {
                for m in &g.members {
                    let mut c = path.clone();
                    c.push(*m);
                    self.tree_node(ui, &c, depth + 1, out);
                }
            }
        }
    }

    fn tree_group_row(
        &self,
        ui: &mut Ui,
        path: &NodePath,
        g: &TreeGroup,
        open: bool,
        depth: usize,
        out: &mut Out,
    ) {
        let t = &self.theme;
        let selected = !self.testbench_shown()
            && self
                .group_ui
                .selected
                .as_ref()
                .is_some_and(|(p, id)| p == path && *id == g.id);
        let (rect, resp) = row(ui, t, ROW_H, selected, format!("group {}", g.label));
        let x = rect.left() + 6.0 + depth as f32 * INDENT;
        let hit = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(20.0, ROW_H));
        let r = ui.interact(hit, resp.id.with("arrow"), Sense::click());
        let icon = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let c = if r.hovered() { color(t.text) } else { dim(t) };
        paint_icon(ui.painter(), hit, icon, c);
        r.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                format!("toggle group {}", g.label),
            )
        });
        // stacked marker: a group of blocks
        let mc = color(t.accent[depth % t.accent.len()]);
        for k in [1.5f32, -1.5] {
            let m = Rect::from_center_size(pos2(x + 25.0 + k, rect.center().y + k), vec2(7.0, 7.0));
            ui.painter().rect_stroke(
                m,
                CornerRadius::same(2),
                Stroke::new(1.2, mc),
                StrokeKind::Inside,
            );
        }
        // the count stays readable however narrow the panel: the label gives way
        let count = format!("×{}", g.members.len());
        let count_w = 8.0 * count.chars().count() as f32 + 10.0;
        ui.painter().text(
            pos2(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            &count,
            FontId::proportional(12.5),
            dim(t),
        );
        clipped_text(
            ui,
            pos2(x + 36.0, rect.center().y),
            Align2::LEFT_CENTER,
            &g.label,
            FontId::monospace(12.5),
            color(t.text),
            (rect.right() - x - 42.0 - count_w).max(24.0),
        );
        let resp = resp.on_hover_text(format!(
            "{} members of {}{}",
            g.members.len(),
            if g.def.is_empty() {
                "several definitions"
            } else {
                &g.def
            },
            if g.user { " (user group)" } else { "" }
        ));
        if r.clicked() {
            out.cmds.push(Cmd::Group(GroupCmd::TreeOpen(
                path.clone(),
                g.id.clone(),
                !open,
            )));
        } else if resp.double_clicked() {
            out.cmds
                .push(Cmd::Group(GroupCmd::Select(path.clone(), g.id.clone())));
            if *self.state.focus() == *path {
                out.cmds.push(Cmd::Group(GroupCmd::Toggle(g.id.clone())));
            }
        } else if resp.clicked() {
            out.cmds
                .push(Cmd::Group(GroupCmd::Select(path.clone(), g.id.clone())));
        }
    }
}
