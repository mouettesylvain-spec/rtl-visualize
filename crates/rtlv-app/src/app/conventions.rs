//! The conventions window (ADR-0012): a window of its own (embedded in the main window where
//! the backend has only one) with the tabs Workspace, User, Presets, Raw file and Dismissed.
//! Per rule: source file, which rule wins and why, and what it matches on the current module.
//! Files changed outside are loaded again; a form with unsaved changes asks first.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, Modifiers, RichText,
    Sense, Stroke, Ui, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, WidgetInfo,
    WidgetType, pos2, vec2,
};
use rtlv_render::Theme;

use super::{App, RuleForm};
use crate::editor::{EditorAction, Layer, Reloaded, RuleDraft, RuleRow};
use crate::pipeline::{PreviewData, Req};
use crate::state::{Action, NodePath};
use crate::theme::{color, semibold};
use crate::widgets::{card, chip, clipped_text, dim, primary_button, section, strong, tint};

/// Below this content width the two columns stack.
const TWO_COLUMNS: f32 = 700.0;
/// How often the convention files are looked at while the window is open.
const POLL: Duration = Duration::from_millis(500);

/// The native window of the conventions (where the backend can open one).
pub fn conventions_viewport() -> ViewportId {
    ViewportId::from_hash_of("rtlv-conventions")
}

/// Tabs of the conventions window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConvTab {
    #[default]
    Workspace,
    User,
    Presets,
    Raw,
    Dismissed,
}

impl ConvTab {
    pub const ALL: [ConvTab; 5] = [
        ConvTab::Workspace,
        ConvTab::User,
        ConvTab::Presets,
        ConvTab::Raw,
        ConvTab::Dismissed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConvTab::Workspace => "Workspace",
            ConvTab::User => "User",
            ConvTab::Presets => "Presets",
            ConvTab::Raw => "Raw file",
            ConvTab::Dismissed => "Dismissed",
        }
    }

    fn layer(self) -> Option<Layer> {
        match self {
            ConvTab::Workspace => Some(Layer::Workspace),
            ConvTab::User => Some(Layer::User),
            ConvTab::Presets => Some(Layer::Preset),
            ConvTab::Raw | ConvTab::Dismissed => None,
        }
    }
}

/// The rule the form edits changed in its file while the form had unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormConflict {
    Changed,
    Removed,
}

/// A rule as it was when the form took it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    key: (Layer, String),
    draft: RuleDraft,
    block: Option<String>,
}

#[derive(Default)]
pub(super) struct ConvWindow {
    tab: ConvTab,
    /// File shown in the raw tab (`false`: user).
    raw_workspace: bool,
    /// Rule whose details are shown.
    selected: Option<(Layer, String)>,
    /// A copy or move onto an existing rule, awaiting confirmation.
    replace: Option<EditorAction>,
    base: Option<Snapshot>,
    conflict: Option<FormConflict>,
    /// The block of the rule whose deletion is being confirmed.
    doomed: Option<((Layer, String), Option<String>)>,
    /// Previews of the module `module` asked for (`None`: not answered yet).
    previews: HashMap<[u8; 32], Option<PreviewData>>,
    module: NodePath,
    /// Fingerprints of the applied conventions and of the selected rule alone.
    applied: Option<[u8; 32]>,
    alone: Option<[u8; 32]>,
    polled: Option<Instant>,
    raise: bool,
}

#[derive(Default)]
struct EditorOut {
    action: Option<EditorAction>,
    load: Option<RuleForm>,
    /// Ask to delete a rule (`Some(None)`: the question is withdrawn).
    ask_delete: Option<Option<(Layer, String)>>,
    ask_replace: Option<Option<EditorAction>>,
    select: Option<(Layer, String)>,
    tab: Option<ConvTab>,
    resolve: Option<bool>,
    undo: bool,
    reload: bool,
    /// File to show in the raw tab.
    raw: Option<Layer>,
    restore: Vec<String>,
    open: Option<(String, u32)>,
}

/// A button whose accessible name says what it acts on.
fn rule_button(ui: &mut Ui, text: &str, accessible: String) -> bool {
    let r = ui.add(egui::Button::new(RichText::new(text).size(12.0)).small());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, accessible.clone()));
    r.clicked()
}

fn message(ui: &mut Ui, t: &Theme, text: String, c: Color32) {
    let accent = crate::theme::to_rgba(c);
    Frame::new()
        .fill(tint(t, accent, 0.12))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(c)).wrap());
        });
}

fn note(ui: &mut Ui, t: &Theme, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(dim(t))).wrap());
}

fn body(ui: &mut Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0)).wrap());
}

fn code(ui: &mut Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text).monospace().size(11.0)).wrap());
}

/// For the status line (a regex error spans several).
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn priority(l: Layer) -> u8 {
    match l {
        Layer::Preset => 0,
        Layer::User => 1,
        Layer::Workspace => 2,
    }
}

fn layer_name(priority: u8) -> &'static str {
    match priority {
        0 => "preset",
        1 => "user",
        _ => "workspace",
    }
}

/// What a rule on its own makes of the module, and what becomes of that under the applied
/// conventions (`in_effect`: no rule of the same name replaces it).
pub fn match_lines(
    rule: &str,
    layer: Layer,
    in_effect: bool,
    alone: &PreviewData,
    applied: &PreviewData,
) -> Vec<String> {
    if alone.module.is_empty() {
        return vec!["no module to preview".to_owned()];
    }
    if alone.bundles.is_empty() {
        return vec![format!(
            "Matches no group on module {} (too few signals, or none match).",
            alone.module
        )];
    }
    let head = if in_effect {
        format!("On module {}:", alone.module)
    } else {
        format!("On module {} it would group (not applied):", alone.module)
    };
    let mut out = vec![head];
    for b in &alone.bundles {
        out.push(format!(
            "{}: {}{}",
            b.name,
            b.members.join("  "),
            if b.incomplete {
                format!("  (incomplete, missing {})", b.missing.join(", "))
            } else {
                String::new()
            }
        ));
    }
    if !in_effect {
        return out;
    }
    // signals another rule gets, or nobody
    let mut lost: Vec<(String, Vec<&str>)> = Vec::new();
    for m in alone.bundles.iter().flat_map(|b| &b.members) {
        let winner = applied.bundles.iter().find(|b| b.members.contains(m));
        let why = match winner {
            Some(w) if w.rule == rule && w.priority == priority(layer) => continue,
            Some(w) if !w.rule.is_empty() => format!(
                "taken by the {} rule {} ({})",
                layer_name(w.priority),
                w.rule,
                match w.priority.cmp(&priority(layer)) {
                    std::cmp::Ordering::Greater => "its layer is higher",
                    std::cmp::Ordering::Equal => "same layer: its longer group wins",
                    std::cmp::Ordering::Less => "it groups more of these signals",
                }
            ),
            Some(w) => format!("part of the typed port {}", w.name),
            None => "left unbundled".to_owned(),
        };
        match lost.iter_mut().find(|l| l.0 == why) {
            Some(l) => l.1.push(m),
            None => lost.push((why, vec![m])),
        }
    }
    if lost.is_empty() {
        out.push("It gets every signal shown.".to_owned());
    }
    for (why, names) in lost {
        out.push(format!("{}: {why}", names.join("  ")));
    }
    out
}

impl App {
    pub fn conventions_tab(&self) -> ConvTab {
        self.conv.tab
    }

    pub fn set_conventions_tab(&mut self, tab: ConvTab) {
        self.conv.tab = tab;
        // an empty form follows the tab
        if let Some(l @ (Layer::User | Layer::Workspace)) = tab.layer()
            && self.form.editing.is_none()
            && self.form.is_blank()
        {
            self.form.layer = l;
        }
    }

    /// Show the details of a rule.
    pub fn select_rule(&mut self, layer: Layer, name: &str) {
        self.conv.selected = Some((layer, name.to_owned()));
    }

    /// Load a rule of the user or workspace file into the form.
    pub fn edit_rule(&mut self, layer: Layer, name: &str) {
        if let Some(i) = self.editor.index_of(layer, name) {
            self.form = RuleForm::edit(layer, &self.editor.layer(layer)[i]);
            self.conv.base = None;
            self.sync_form();
        }
    }

    /// Show the raw text of the user or workspace file.
    pub fn show_raw_file(&mut self, layer: Layer) {
        self.conv.raw_workspace = layer == Layer::Workspace;
        self.set_conventions_tab(ConvTab::Raw);
    }

    pub fn form_conflict(&self) -> Option<FormConflict> {
        self.conv.conflict
    }

    /// Answer the conflict prompt: keep the form (saving it then overwrites the file's version)
    /// or take the version of the file.
    pub fn resolve_conflict(&mut self, keep_mine: bool) {
        let Some(c) = self.conv.conflict.take() else {
            return;
        };
        let Some((layer, name)) = self.form.editing.clone() else {
            return;
        };
        let now = self.snapshot(layer, &name);
        match (keep_mine, c, now) {
            (true, FormConflict::Changed, now) => self.conv.base = now,
            (false, _, Some(now)) => {
                self.form = RuleForm::edit(layer, &now.draft);
                self.conv.base = Some(now);
            }
            // the rule is gone: what is kept becomes a new rule
            (true, ..) => {
                self.form.editing = None;
                self.conv.base = None;
            }
            (false, _, None) => self.clear_form(),
        }
        self.form_seen = None;
    }

    /// Take back the latest change of the convention files.
    pub fn undo_conventions(&mut self) {
        let before = self.editor.effective().fingerprint();
        match self.editor.undo() {
            Ok(what) => {
                self.notice = Some(format!("undone: {what}"));
                self.push_conventions();
            }
            Err(e) => {
                self.notice = Some(e);
                if self.rules_loaded_since(before) {
                    self.push_conventions();
                }
            }
        }
    }

    /// Load convention files that changed on disk.
    pub fn poll_conventions(&mut self) {
        match self.editor.reload_changed() {
            Reloaded::Same => {}
            Reloaded::Applied(was_broken) => {
                if was_broken.is_some() && self.notice == was_broken.as_deref().map(one_line) {
                    self.notice = None;
                }
                self.push_conventions();
            }
            // half-typed: the view keeps the rules it has
            Reloaded::Broken(why) => self.notice = Some(one_line(&why)),
        }
        self.sync_form();
    }

    /// Open the window, or bring it to the front.
    pub(super) fn show_conventions(&mut self) {
        self.conv.raise = self.editor_open;
        self.set_editor_open(true);
    }

    fn clear_form(&mut self) {
        self.form = RuleForm {
            layer: self.form.layer,
            ..RuleForm::default()
        };
        self.conv.base = None;
        self.conv.conflict = None;
    }

    fn snapshot(&self, layer: Layer, name: &str) -> Option<Snapshot> {
        let i = self.editor.index_of(layer, name)?;
        Some(Snapshot {
            key: (layer, name.to_owned()),
            // as the form would give it back
            draft: RuleForm::edit(layer, &self.editor.layer(layer)[i]).draft(),
            block: self.editor.block_text(layer, i).map(str::to_owned),
        })
    }

    /// Compare the edited rule with what the form started from: a clean form follows the file,
    /// a form with changes asks.
    pub(super) fn sync_form(&mut self) {
        if let Some((key, block)) = &self.conv.doomed {
            let now = self.snapshot(key.0, &key.1).and_then(|s| s.block);
            if self.confirm_delete.as_ref() != Some(key) || now != *block {
                self.confirm_delete = None;
                self.conv.doomed = None;
            }
        }
        let Some((layer, name)) = self.form.editing.clone() else {
            self.conv.base = None;
            self.conv.conflict = None;
            return;
        };
        // a file that cannot be read says nothing about the rule
        if self.editor.read_only(layer).is_some() {
            return;
        }
        let now = self.snapshot(layer, &name);
        let base = match &self.conv.base {
            Some(b) if b.key == (layer, name.clone()) => b,
            _ => {
                self.conv.base = now;
                self.conv.conflict = None;
                return;
            }
        };
        let draft = self.form.draft();
        let dirty = draft != base.draft || self.form.layer != layer;
        match now {
            Some(now) if now == *base => self.conv.conflict = None,
            Some(now) if !dirty => {
                self.form = RuleForm::edit(layer, &now.draft);
                self.conv.base = Some(now);
                self.conv.conflict = None;
            }
            Some(now) if draft == now.draft => {
                self.conv.base = Some(now);
                self.conv.conflict = None;
            }
            Some(_) => self.conv.conflict = Some(FormConflict::Changed),
            None if !dirty => self.clear_form(),
            None => self.conv.conflict = Some(FormConflict::Removed),
        }
    }

    /// A preview of the current module answered by the worker.
    pub(super) fn conventions_preview(&mut self, p: &NodePath, fp: [u8; 32], data: &PreviewData) {
        if *p == self.conv.module
            && let Some(slot) = self.conv.previews.get_mut(&fp)
        {
            *slot = Some(data.clone());
        }
    }

    /// Recompute the draft candidate and ask the worker for previews when anything changed.
    pub(super) fn refresh_preview(&mut self) {
        if !self.editor_open || self.service.is_none() {
            return;
        }
        if self.form_seen.as_ref() != Some(&self.form) {
            self.form_seen = Some(self.form.clone());
            self.form_candidate = if self.form.is_blank() {
                None
            } else {
                Some(self.editor.effective_with(
                    self.form.layer,
                    self.form.replaces(&self.editor),
                    &self.form.draft(),
                ))
            };
        }
        let applied = self.editor.effective();
        let conv = match &self.form_candidate {
            Some(Ok(c)) => c.clone(),
            _ => applied.clone(),
        };
        let path = self
            .state
            .selection()
            .cloned()
            .unwrap_or_else(|| self.state.focus().clone());
        // `preview_req` is forgotten whenever the design or the conventions change
        if self.preview_req.is_none() || self.conv.module != path {
            self.conv.previews.clear();
            self.conv.module = path.clone();
        }
        let key = (path.clone(), conv.fingerprint());
        if self.preview_req.as_ref() != Some(&key) {
            self.preview_req = Some(key);
            self.send(Req::Preview(path.clone(), conv));
        }
        let alone = self.conv.selected.as_ref().and_then(|(l, n)| {
            let i = self.editor.index_of(*l, n)?;
            self.editor.alone(*l, i)
        });
        self.conv.applied = Some(applied.fingerprint());
        self.conv.alone = alone.as_ref().map(|c| c.fingerprint());
        for c in [Some(applied), alone].into_iter().flatten() {
            let fp = c.fingerprint();
            if let Entry::Vacant(slot) = self.conv.previews.entry(fp) {
                slot.insert(None);
                self.send(Req::Preview(path.clone(), c));
            }
        }
    }

    fn cached_preview(&self, fp: Option<[u8; 32]>) -> Option<&PreviewData> {
        self.conv.previews.get(&fp?)?.as_ref()
    }

    pub(super) fn conventions_window(&mut self, ctx: &egui::Context) {
        if self.conv.polled.is_none_or(|t| t.elapsed() >= POLL) {
            self.conv.polled = Some(Instant::now());
            self.poll_conventions();
        }
        ctx.request_repaint_after(POLL);
        let id = conventions_viewport();
        if std::mem::take(&mut self.conv.raise) {
            ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
        }
        let builder = ViewportBuilder::default()
            .with_title("rtlv conventions")
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([560.0, 420.0])
            .with_decorations(!self.custom_frame);
        let mut out = EditorOut::default();
        let mut open = true;
        ctx.show_viewport_immediate(id, builder, |ctx, class| {
            if class == ViewportClass::Embedded {
                self.embedded_window(ctx, &mut open, &mut out);
            } else {
                self.native_window(ctx, &mut open, &mut out);
            }
        });
        if !open {
            self.editor_open = false;
            self.confirm_delete = None;
            self.conv.replace = None;
        }
        self.conventions_output(out);
    }

    fn embedded_window(&mut self, ctx: &egui::Context, open: &mut bool, out: &mut EditorOut) {
        let screen = ctx.screen_rect();
        let size = vec2(
            (screen.width() - 80.0).min(940.0),
            (screen.height() - 140.0).min(660.0),
        );
        egui::Window::new("Conventions")
            .open(open)
            .resizable(true)
            .collapsible(false)
            .default_size(size)
            .min_width(380.0)
            .min_height(260.0)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .constrain_to(screen)
            .show(ctx, |ui| self.conventions_body(ui, out));
    }

    fn native_window(&mut self, ctx: &egui::Context, open: &mut bool, out: &mut EditorOut) {
        let t = self.theme.clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            *open = false;
        }
        let typing = ctx.wants_keyboard_input();
        ctx.input_mut(|i| {
            if typing {
                return;
            }
            if i.consume_key(Modifiers::COMMAND, Key::Z) || i.consume_key(Modifiers::CTRL, Key::Z) {
                out.undo = true;
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                if self.confirm_delete.is_some() || self.conv.replace.is_some() {
                    out.ask_delete = Some(None);
                    out.ask_replace = Some(None);
                } else {
                    *open = false;
                }
            }
        });
        if self.custom_frame {
            egui::TopBottomPanel::top("conventions_title")
                .frame(super::panels::bar_frame(&t, 8))
                .show(ctx, |ui| {
                    self.title_drag_area(ui);
                    ui.horizontal(|ui| {
                        let rt = strong(ui, "rtlv conventions", 13.5);
                        ui.label(rt);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            self.window_buttons(ui)
                        });
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(super::panels::side_frame(&t))
            .show(ctx, |ui| self.conventions_body(ui, out));
        self.window_edges(ctx);
    }

    fn conventions_output(&mut self, out: EditorOut) {
        if let Some(t) = out.tab {
            // "show raw file" of a layer tab shows that layer's file
            if t == ConvTab::Raw
                && let Some(l @ (Layer::User | Layer::Workspace)) = self.conv.tab.layer()
            {
                self.conv.raw_workspace = l == Layer::Workspace;
            }
            self.set_conventions_tab(t);
        }
        if let Some(l) = out.raw {
            self.conv.raw_workspace = l == Layer::Workspace;
        }
        if let Some((l, n)) = out.select {
            self.conv.selected = Some((l, n));
        }
        if let Some(q) = out.ask_delete {
            self.confirm_delete = q.clone();
            self.conv.doomed = q.map(|k| {
                let block = self.snapshot(k.0, &k.1).and_then(|s| s.block);
                (k, block)
            });
        }
        if let Some(q) = out.ask_replace {
            self.conv.replace = q;
        }
        if out.reload {
            let before = self.editor.effective().fingerprint();
            self.editor.reload();
            if self.editor.effective().fingerprint() != before || self.conventions.is_none() {
                self.push_conventions();
            }
        }
        if let Some(f) = out.load {
            self.form = f;
            self.conv.base = None;
        }
        if let Some(keep) = out.resolve {
            self.resolve_conflict(keep);
        }
        if let Some(a) = out.action {
            let saved = matches!(
                a,
                EditorAction::Add(..) | EditorAction::Edit(..) | EditorAction::CopyEdited { .. }
            );
            // the edited rule leaves its layer by this very action
            let gone = self.form.editing.as_ref().is_some_and(|(l, n)| match &a {
                EditorAction::Delete(dl, i) => dl == l && self.editor.index_of(*l, n) == Some(*i),
                EditorAction::Move { from, name, .. } => from == l && name == n,
                _ => false,
            });
            let import = matches!(a, EditorAction::Import(..));
            self.import_failed = false;
            match self.editor_action(a) {
                Ok(_) if saved || gone => self.clear_form(),
                Ok(_) => {}
                Err(_) => self.import_failed = import,
            }
        }
        if out.undo {
            self.undo_conventions();
        }
        if !out.restore.is_empty() {
            self.dispatch(Action::RestoreSuggestions(out.restore));
        }
        if let Some((file, line)) = out.open {
            self.open_in_editor(&file, line, 0);
        }
        self.sync_form();
    }

    fn conventions_body(&mut self, ui: &mut Ui, out: &mut EditorOut) {
        let t = self.theme.clone();
        self.conventions_header(ui, &t, out);
        ui.add_space(4.0);
        let view_h = ui.available_height();
        let tab = self.conv.tab;
        egui::ScrollArea::vertical()
            .id_salt(("conventions", tab.label()))
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                match tab {
                    ConvTab::Raw => self.raw_tab(ui, &t, view_h, out),
                    ConvTab::Dismissed => self.dismissed_tab(ui, &t, out),
                    _ => {
                        let layer = tab.layer().expect("a layer tab");
                        let preset = layer == Layer::Preset;
                        // what is left for the rule list around the other cards
                        let list_h = (view_h - if preset { 70.0 } else { 390.0 }).max(150.0);
                        if ui.available_width() >= TWO_COLUMNS {
                            ui.columns(2, |c| {
                                // columns justify by default, which spreads wrapped text apart
                                let plain = Layout::top_down(Align::Min);
                                c[0].with_layout(plain, |ui| {
                                    self.rules_card(ui, &t, layer, list_h, out);
                                    if !preset {
                                        self.file_card(ui, &t, layer, out);
                                        self.io_card(ui, &t, layer, out);
                                    }
                                });
                                c[1].with_layout(plain, |ui| {
                                    self.detail_card(ui, &t, layer, out);
                                    if !preset {
                                        self.form_card(ui, &t, out);
                                        self.preview_card(ui, &t);
                                    }
                                });
                            });
                        } else {
                            self.rules_card(ui, &t, layer, 220.0, out);
                            self.detail_card(ui, &t, layer, out);
                            if !preset {
                                self.form_card(ui, &t, out);
                                self.preview_card(ui, &t);
                                self.file_card(ui, &t, layer, out);
                                self.io_card(ui, &t, layer, out);
                            }
                        }
                    }
                }
            });
    }

    /// Tabs, undo, and whatever needs the user's attention.
    fn conventions_header(&self, ui: &mut Ui, t: &Theme, out: &mut EditorOut) {
        ui.horizontal_wrapped(|ui| {
            for tab in ConvTab::ALL {
                let text = match tab {
                    ConvTab::Dismissed if !self.state.session.dismissed.is_empty() => {
                        format!("{} ({})", tab.label(), self.state.session.dismissed.len())
                    }
                    _ => tab.label().to_owned(),
                };
                let r = ui.selectable_label(self.conv.tab == tab, text);
                let name = format!("tab {}", tab.label());
                r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name.clone()));
                if r.clicked() {
                    out.tab = Some(tab);
                }
            }
            ui.separator();
            let undo = self.editor.undo_label();
            let r = ui.add_enabled(undo.is_some(), egui::Button::new("Undo").small());
            let r = match undo {
                Some(what) => r.on_hover_text(format!("Undo: {what}")),
                None => r,
            };
            if r.clicked() {
                out.undo = true;
            }
            if ui
                .small_button("Reload files")
                .on_hover_text("Read the convention files again")
                .clicked()
            {
                out.reload = true;
            }
        });
        let error = ui.visuals().error_fg_color;
        let warn = ui.visuals().warn_fg_color;
        for l in [Layer::User, Layer::Workspace] {
            // the raw tab reports the problem of the file it shows next to its text
            if self.conv.tab != ConvTab::Raw
                && let Some(why) = self.editor.read_only(l)
            {
                message(ui, t, why, error);
            }
        }
        if !self.import_failed
            && !self.editor.error_is_load()
            && let Some(e) = &self.editor.error
        {
            message(ui, t, format!("error: {e}"), error);
        }
        if let (Some(c), Some((layer, name))) = (self.conv.conflict, &self.form.editing) {
            let what = match c {
                FormConflict::Changed => "changed",
                FormConflict::Removed => "was removed",
            };
            message(
                ui,
                t,
                format!(
                    "Conflict: the {} rule `{name}` {what} in its file while the form has unsaved \
                     changes.",
                    layer.label()
                ),
                warn,
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("Keep my edits").clicked() {
                    out.resolve = Some(true);
                }
                let theirs = match c {
                    FormConflict::Changed => "Load the file's version",
                    FormConflict::Removed => "Discard my edits",
                };
                if ui.button(theirs).clicked() {
                    out.resolve = Some(false);
                }
            });
        }
        if let Some(
            a @ (EditorAction::Copy { name, to, .. } | EditorAction::Move { name, to, .. }),
        ) = &self.conv.replace
        {
            message(
                ui,
                t,
                format!("The {} file already has a rule `{name}`.", to.label()),
                warn,
            );
            ui.horizontal(|ui| {
                if ui.button("Replace it").clicked() {
                    let mut a = a.clone();
                    if let EditorAction::Copy { replace, .. } | EditorAction::Move { replace, .. } =
                        &mut a
                    {
                        *replace = true;
                    }
                    out.action = Some(a);
                    out.ask_replace = Some(None);
                }
                if ui.button("Cancel").clicked() {
                    out.ask_replace = Some(None);
                }
            });
        }
    }

    /// Copy (or move) a rule, asking first when that replaces one.
    fn transfer(&self, out: &mut EditorOut, from: Layer, name: &str, to: Layer, remove: bool) {
        let name = name.to_owned();
        let a = if remove {
            EditorAction::Move {
                from,
                name: name.clone(),
                to,
                replace: false,
            }
        } else {
            EditorAction::Copy {
                from,
                name: name.clone(),
                to,
                replace: false,
            }
        };
        if self.editor.index_of(to, &name).is_some() {
            out.ask_replace = Some(Some(a));
        } else {
            out.action = Some(a);
        }
    }

    fn rules_card(&self, ui: &mut Ui, t: &Theme, layer: Layer, list_h: f32, out: &mut EditorOut) {
        section(ui, t, "Rules", |ui| {
            note(
                ui,
                t,
                match layer {
                    Layer::Preset => "Built in and read-only. Copy one to change it.",
                    Layer::User => {
                        "Yours, for every project. They replace presets of the same name."
                    }
                    Layer::Workspace => {
                        "Of this project. They replace user and preset rules of the same name."
                    }
                },
            );
            let rows: Vec<RuleRow> = self
                .editor
                .rows()
                .into_iter()
                .filter(|r| r.layer == layer)
                .collect();
            if rows.is_empty() {
                note(
                    ui,
                    t,
                    "No rules in this file yet. Use the form, or copy a preset.",
                );
            }
            egui::ScrollArea::vertical()
                .id_salt(("rule_list", layer.label()))
                .max_height(list_h)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (i, row) in rows.iter().enumerate() {
                        if i > 0 {
                            let (r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 1.0),
                                Sense::hover(),
                            );
                            ui.painter().hline(
                                r.x_range(),
                                r.center().y,
                                Stroke::new(1.0, color(t.border)),
                            );
                        }
                        ui.push_id(i, |ui| self.rule_row(ui, t, row, out));
                    }
                });
        });
    }

    fn rule_row(&self, ui: &mut Ui, t: &Theme, row: &RuleRow, out: &mut EditorOut) {
        let name = row.rule.name.clone();
        let layer = row.layer.label();
        let shadow = row
            .overridden_by
            .map(|l| format!("overridden by {}", l.label()));
        let is = |k: &Option<(Layer, String)>| {
            k.as_ref()
                .is_some_and(|(l, n)| *l == row.layer && *n == name)
        };
        let marked = is(&self.conv.selected) || is(&self.form.editing);
        let confirming = is(&self.confirm_delete);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 38.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                if row.layer == Layer::Preset {
                    for (to, word) in [(Layer::Workspace, "To workspace"), (Layer::User, "To user")]
                    {
                        if rule_button(ui, word, format!("copy {name} to {}", to.label())) {
                            self.transfer(out, row.layer, &name, to, false);
                        }
                    }
                } else if confirming {
                    if rule_button(ui, "Cancel", "cancel delete".to_owned()) {
                        out.ask_delete = Some(None);
                    }
                    if rule_button(ui, "Delete rule", format!("confirm delete {layer} {name}")) {
                        out.action = Some(EditorAction::Delete(row.layer, row.index));
                        out.ask_delete = Some(None);
                    }
                    ui.label(
                        RichText::new("Delete?")
                            .size(12.0)
                            .color(ui.visuals().warn_fg_color),
                    );
                } else {
                    if rule_button(ui, "Delete", format!("delete {layer} {name}")) {
                        out.ask_delete = Some(Some((row.layer, name.clone())));
                    }
                    if rule_button(ui, "Edit", format!("edit {layer} {name}")) {
                        out.load = Some(RuleForm::edit(row.layer, &row.rule));
                        out.select = Some((row.layer, name.clone()));
                    }
                }
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                if resp.clicked() {
                    out.select = Some((row.layer, name.clone()));
                }
                if marked {
                    ui.painter()
                        .rect_filled(r, CornerRadius::same(7), tint(t, t.select, 0.2));
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(r, CornerRadius::same(7), tint(t, t.hover, 0.12));
                }
                clipped_text(
                    ui,
                    pos2(r.left() + 6.0, r.top() + 10.0),
                    Align2::LEFT_CENTER,
                    &name,
                    FontId::new(13.0, semibold(ui.ctx())),
                    if shadow.is_some() {
                        dim(t)
                    } else {
                        color(t.text)
                    },
                    r.width() - 10.0,
                );
                let here = self.cached_preview(self.conv.applied).map(|p| {
                    p.bundles
                        .iter()
                        .filter(|b| b.rule == name && b.priority == priority(row.layer))
                        .count()
                });
                let state = match (&shadow, here) {
                    (Some(s), _) => s.clone(),
                    (None, Some(0)) => "in effect, no match here".to_owned(),
                    (None, Some(n)) => format!("{} here", plural(n, "bundle")),
                    (None, None) => "in effect".to_owned(),
                };
                let line = self
                    .editor
                    .source(row.layer, row.index)
                    .line
                    .map(|l| format!("line {l} · "))
                    .unwrap_or_default();
                clipped_text(
                    ui,
                    pos2(r.left() + 6.0, r.top() + 27.0),
                    Align2::LEFT_CENTER,
                    &format!("{line}{state}"),
                    FontId::proportional(11.5),
                    dim(t),
                    r.width() - 10.0,
                );
                let label = format!(
                    "[{layer}] {name} min {}{}",
                    row.rule.min_members,
                    shadow
                        .as_ref()
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default()
                );
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, label.clone()));
            },
        );
    }

    /// Source, override status, content and matches of the selected rule of this tab.
    fn detail_card(&self, ui: &mut Ui, t: &Theme, layer: Layer, out: &mut EditorOut) {
        let row = self
            .conv
            .selected
            .as_ref()
            .filter(|s| s.0 == layer)
            .and_then(|(l, n)| {
                self.editor
                    .rows()
                    .into_iter()
                    .rfind(|r| r.layer == *l && r.rule.name == *n)
            });
        let Some(row) = row else {
            if layer == Layer::Preset {
                section(ui, t, "Rule details", |ui| {
                    note(
                        ui,
                        t,
                        "Select a rule to see its pattern, roles, TOML and matches.",
                    );
                });
            }
            return;
        };
        let name = row.rule.name.clone();
        section(ui, t, "Rule details", |ui| {
            let rt = strong(ui, format!("{name} ({} rule)", layer.label()), 13.0);
            ui.add(egui::Label::new(rt).wrap());
            let source = self.editor.source(layer, row.index);
            body(ui, format!("source: {}", source.describe()));
            body(ui, self.editor.status(&row));
            let d = &row.rule;
            // taken outside the grid, whose cells have no width of their own yet
            let w = (ui.available_width() - 92.0).max(120.0);
            egui::Grid::new("rule_detail")
                .num_columns(2)
                .spacing(vec2(10.0, 3.0))
                .show(ui, |ui| {
                    let min = d.min_members.to_string();
                    let list = |v: &[String]| v.join(", ");
                    for (k, v) in [
                        ("pattern", d.pattern.clone()),
                        ("group by", d.group_by.clone()),
                        ("min signals", min),
                        ("required", list(&d.required)),
                        ("master out", list(&d.master)),
                        ("slave out", list(&d.slave)),
                        ("colour", d.color.clone()),
                    ] {
                        if v.is_empty() {
                            continue;
                        }
                        ui.label(RichText::new(k).size(12.0).color(dim(t)));
                        ui.vertical(|ui| {
                            ui.set_width(w);
                            code(ui, v);
                        });
                        ui.end_row();
                    }
                });
            if let Some(block) = self.editor.block_text(layer, row.index) {
                note(ui, t, "TOML as written");
                egui::ScrollArea::vertical()
                    .id_salt("detail_toml")
                    .max_height(130.0)
                    .show(ui, |ui| code(ui, block));
            }
            match (
                self.cached_preview(self.conv.alone),
                self.cached_preview(self.conv.applied),
            ) {
                (Some(alone), Some(applied)) => {
                    let lines =
                        match_lines(&name, layer, row.overridden_by.is_none(), alone, applied);
                    egui::ScrollArea::vertical()
                        .id_salt("detail_matches")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for l in lines {
                                body(ui, l);
                            }
                        });
                }
                _ => note(ui, t, "match preview: no module shown yet"),
            }
            ui.horizontal_wrapped(|ui| {
                for to in [Layer::User, Layer::Workspace] {
                    if to == layer {
                        continue;
                    }
                    let w = to.label();
                    if rule_button(ui, &format!("Copy to {w}"), format!("copy selected to {w}")) {
                        self.transfer(out, layer, &name, to, false);
                    }
                    if layer != Layer::Preset
                        && rule_button(ui, &format!("Move to {w}"), format!("move selected to {w}"))
                    {
                        self.transfer(out, layer, &name, to, true);
                    }
                }
                if let (Some(p), Some(line), None) = (&source.path, source.line, source.preset)
                    && rule_button(ui, "Open in editor", "open selected in editor".to_owned())
                {
                    out.open = Some((p.display().to_string(), line as u32));
                }
            });
        });
    }

    fn form_card(&mut self, ui: &mut Ui, t: &Theme, out: &mut EditorOut) {
        let editing = self.form.editing.is_some();
        let replaces = self.form.replaces(&self.editor);
        let title = if editing { "Edit rule" } else { "New rule" };
        // inline validation of the draft (nothing is applied until it is valid and confirmed)
        let draft_err = match &self.form_candidate {
            Some(Err(e)) => Some(e.clone()),
            _ => None,
        };
        section(ui, t, title, |ui| {
            let field_w = (ui.available_width() - 108.0).max(140.0);
            egui::Grid::new("rule_form")
                .num_columns(2)
                .min_col_width(92.0)
                .spacing(vec2(12.0, 7.0))
                .show(ui, |ui| {
                    let f = &mut self.form;
                    note(ui, t, "Layer");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut f.layer, Layer::User, "user");
                        ui.radio_value(&mut f.layer, Layer::Workspace, "workspace");
                    });
                    ui.end_row();
                    let text =
                        |ui: &mut Ui, label: &str, v: &mut String, hint: &str, mono: bool| {
                            ui.label(RichText::new(label).size(12.0).color(dim(t)));
                            let mut e = egui::TextEdit::singleline(v)
                                .id_salt(label)
                                .hint_text(hint)
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(field_w - 16.0);
                            if mono {
                                e = e.font(egui::TextStyle::Monospace);
                            }
                            ui.add(e);
                            ui.end_row();
                        };
                    text(ui, "Name", &mut f.name, "e.g. APB", false);
                    ui.label(RichText::new("Regex").size(12.0).color(dim(t)))
                        .on_hover_text("needs a `sig` capture group");
                    ui.add(
                        egui::TextEdit::singleline(&mut f.pattern)
                            .id_salt("Regex")
                            .hint_text("^(?P<pfx>.*?)p(?P<sig>sel|enable)$")
                            .font(egui::TextStyle::Monospace)
                            .margin(Margin::symmetric(8, 5))
                            .desired_width(field_w - 16.0),
                    );
                    ui.end_row();
                    text(ui, "Group by", &mut f.group_by, "pfx", true);
                    ui.label(RichText::new("Min signals").size(12.0).color(dim(t)));
                    ui.add(egui::DragValue::new(&mut f.min_members).range(1..=1000));
                    ui.end_row();
                    text(ui, "Required", &mut f.required, "sel, enable", true);
                    text(ui, "Master out", &mut f.master, "sel, addr, wdata", true);
                    text(ui, "Slave out", &mut f.slave, "rdata, ready", true);
                    text(ui, "Colour", &mut f.color, "accent-apb", false);
                });
            note(ui, t, "The regex needs a `sig` capture group.");
            if let Some((from, name)) = &self.form.editing
                && *from != self.form.layer
            {
                note(
                    ui,
                    t,
                    format!(
                        "`{name}` stays in the {} layer; saving adds a copy to the {} layer.",
                        from.label(),
                        self.form.layer.label()
                    ),
                );
            }
            if let Some(e) = &draft_err {
                let c = ui.visuals().error_fg_color;
                message(ui, t, format!("error: {e}"), c);
            }
            ui.horizontal(|ui| {
                let label = match &self.form.editing {
                    Some(_) if replaces.is_some() => "Update rule".to_owned(),
                    Some((from, _)) if *from != self.form.layer => {
                        format!("Copy to {}", self.form.layer.label())
                    }
                    _ => "Add rule".to_owned(),
                };
                let ready = !self.form.is_blank() && self.conv.conflict.is_none();
                if primary_button(ui, t, &label, ready).clicked() {
                    let draft = self.form.draft();
                    out.action = Some(match (replaces, &self.form.editing) {
                        (Some(i), _) => EditorAction::Edit(self.form.layer, i, draft),
                        (None, Some((from, name))) if *from != self.form.layer => {
                            EditorAction::CopyEdited {
                                from: *from,
                                name: name.clone(),
                                to: self.form.layer,
                                draft,
                            }
                        }
                        (None, _) => EditorAction::Add(self.form.layer, draft),
                    });
                }
                if ui.button("Clear form").clicked() {
                    out.load = Some(RuleForm {
                        layer: self.form.layer,
                        ..RuleForm::default()
                    });
                }
            });
        });
    }

    fn preview_card(&self, ui: &mut Ui, t: &Theme) {
        section(ui, t, "Live preview", |ui| {
            let Some(p) = &self.preview else {
                note(ui, t, "no module selected / loading");
                return;
            };
            let draft = matches!(self.form_candidate, Some(Ok(_)));
            note(
                ui,
                t,
                format!(
                    "module {}: {} bundles, {} unbundled ports{}",
                    p.data.module,
                    p.data.bundles.len(),
                    p.data.unbundled,
                    if draft { " (with unsaved draft)" } else { "" }
                ),
            );
            for b in &p.data.bundles {
                card(ui, t, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let rt = strong(ui, format!("bundle {} {}", b.kind, b.name), 13.0);
                        ui.label(rt);
                        chip(ui, t, &b.role, t.accent[0]);
                        if b.incomplete {
                            chip(ui, t, "INCOMPLETE", t.accent[4]);
                        }
                    });
                    note(
                        ui,
                        t,
                        format!(
                            "{} signals · rule {} · layer {}",
                            b.members.len(),
                            b.rule,
                            b.priority
                        ),
                    );
                    if b.incomplete {
                        let c = ui.visuals().warn_fg_color;
                        ui.label(
                            RichText::new(format!("missing {}", b.missing.join(", ")))
                                .size(12.0)
                                .color(c),
                        );
                    }
                    code(ui, b.members.join("  "));
                });
            }
        });
    }

    /// Where the layer of the tab lives.
    fn file_card(&self, ui: &mut Ui, t: &Theme, layer: Layer, out: &mut EditorOut) {
        section(ui, t, "File", |ui| {
            match self.editor.read_path(layer) {
                Some(p) => {
                    let state = if self.editor.text(layer).is_some() {
                        ""
                    } else {
                        " (not created yet)"
                    };
                    note(
                        ui,
                        t,
                        format!("{} file: {}{state}", layer.label(), p.display()),
                    );
                }
                None => note(
                    ui,
                    t,
                    "No file: open a design to have a workspace file; until then rules are kept in \
                     memory only.",
                ),
            }
            let warn = ui.visuals().warn_fg_color;
            for w in self.editor.file_warnings(layer) {
                message(ui, t, format!("warning: {w}"), warn);
            }
            if rule_button(ui, "Show raw file", format!("raw {} file", layer.label())) {
                out.tab = Some(ConvTab::Raw);
            }
        });
    }

    fn io_card(&mut self, ui: &mut Ui, t: &Theme, layer: Layer, out: &mut EditorOut) {
        let word = layer.label();
        section(ui, t, "Import / export TOML", |ui| {
            note(
                ui,
                t,
                "Import adds the pasted rules and replaces those of the same name; the rest of the \
                 file stays.",
            );
            egui::ScrollArea::vertical()
                .id_salt("toml_scroll")
                .max_height(90.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.import_text)
                            .id_salt("toml_text")
                            .code_editor()
                            .hint_text("[[bundle]]\nname = \"…\"")
                            .desired_rows(4)
                            .desired_width(f32::INFINITY),
                    );
                });
            ui.horizontal_wrapped(|ui| {
                if ui.button(format!("Export {word}")).clicked() {
                    self.import_text = self.editor.export(layer);
                }
                if ui.button(format!("Import to {word}")).clicked() {
                    out.action = Some(EditorAction::Import(layer, self.import_text.clone()));
                }
            });
            if self.import_failed
                && let Some(e) = &self.editor.error
            {
                let c = ui.visuals().error_fg_color;
                message(ui, t, format!("error: {e}"), c);
            }
        });
    }

    fn raw_tab(&self, ui: &mut Ui, t: &Theme, view_h: f32, out: &mut EditorOut) {
        let layer = if self.conv.raw_workspace {
            Layer::Workspace
        } else {
            Layer::User
        };
        ui.horizontal(|ui| {
            for (l, word) in [
                (Layer::User, "user file"),
                (Layer::Workspace, "workspace file"),
            ] {
                if ui.radio(layer == l, word).clicked() {
                    out.raw = Some(l);
                }
            }
        });
        let path = self.editor.read_path(layer);
        match &path {
            Some(p) => note(ui, t, p.display().to_string()),
            None => note(ui, t, "this layer has no file"),
        }
        let error = ui.visuals().error_fg_color;
        let warn = ui.visuals().warn_fg_color;
        let problem = self.editor.problem(layer);
        if let Some(p) = problem {
            message(ui, t, p.to_string(), error);
        }
        for w in self.editor.file_warnings(layer) {
            message(ui, t, format!("warning: {w}"), warn);
        }
        if let Some(p) = &path
            && self.editor.text(layer).is_some()
            && ui.button("Open file in editor").clicked()
        {
            let line = problem.and_then(|p| p.line).unwrap_or(1);
            out.open = Some((p.display().to_string(), line as u32));
        }
        let Some(text) = self.editor.text(layer) else {
            note(ui, t, "There is no file yet; saving a rule creates it.");
            return;
        };
        let lines: Vec<&str> = text.lines().collect();
        let bad = problem.and_then(|p| p.line);
        card(ui, t, |ui| {
            let h = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::both()
                .id_salt(("raw", layer.label()))
                .max_height((view_h - 190.0).max(160.0))
                .auto_shrink([false, true])
                .show_rows(ui, h, lines.len(), |ui, range| {
                    for i in range {
                        let n = i + 1;
                        let mut rt = RichText::new(format!("{n:>4}  {}", lines[i]))
                            .monospace()
                            .size(11.5);
                        if bad == Some(n) {
                            rt = rt.color(error).underline();
                        }
                        ui.add(egui::Label::new(rt).wrap_mode(egui::TextWrapMode::Extend));
                    }
                });
        });
    }

    fn dismissed_tab(&self, ui: &mut Ui, t: &Theme, out: &mut EditorOut) {
        let s = &self.state.session;
        section(ui, t, "Dismissed suggestions", |ui| {
            if s.dismissed.is_empty() {
                note(ui, t, "Nothing has been dismissed.");
                return;
            }
            note(
                ui,
                t,
                "Restored suggestions are offered again in the info panel of their module.",
            );
            if ui.button("Restore all").clicked() {
                out.restore = s.dismissed.iter().cloned().collect();
            }
            for fp in &s.dismissed {
                let (title, signals) = match s.dismissed_info.get(fp) {
                    Some(i) => (
                        format!("{} in module {}", i.name, i.module),
                        i.signals.join("  "),
                    ),
                    None => (
                        format!("suggestion {}", fp.chars().take(12).collect::<String>()),
                        "(dismissed before details were recorded)".to_owned(),
                    ),
                };
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if rule_button(ui, "Restore", format!("restore {title}")) {
                        out.restore = vec![fp.clone()];
                    }
                    body(ui, title.clone());
                });
                code(ui, signals);
            }
        });
    }
}
