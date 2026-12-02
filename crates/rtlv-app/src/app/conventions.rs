//! The convention editor window: rule list, rule form, live preview and TOML import/export,
//! each in its own titled card.

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Sense, Stroke,
    Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use rtlv_render::Theme;

use super::{App, RuleForm};
use crate::editor::{EditorAction, Layer, RuleRow};
use crate::pipeline::Req;
use crate::theme::{color, semibold};
use crate::widgets::{card, chip, clipped_text, dim, primary_button, section, strong, tint};

/// Below this content width the two columns stack.
const TWO_COLUMNS: f32 = 700.0;

#[derive(Default)]
struct EditorOut {
    action: Option<EditorAction>,
    load: Option<RuleForm>,
}

/// A button whose accessible name says which rule it acts on.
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

impl App {
    /// Recompute the draft candidate and ask the worker for a preview when anything changed.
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
                    self.form.editing,
                    &self.form.draft(),
                ))
            };
        }
        let conv = match &self.form_candidate {
            Some(Ok(c)) => c.clone(),
            _ => self.editor.effective(),
        };
        let path = self
            .state
            .selection()
            .cloned()
            .unwrap_or_else(|| self.state.focus().clone());
        let key = (path.clone(), conv.fingerprint());
        if self.preview_req.as_ref() != Some(&key) {
            self.preview_req = Some(key);
            self.send(Req::Preview(path, conv));
        }
    }

    pub(super) fn editor_window(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        let size = vec2(
            (screen.width() - 80.0).min(940.0),
            (screen.height() - 140.0).min(640.0),
        );
        let mut open = true;
        let mut out = EditorOut::default();
        egui::Window::new("Conventions")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size(size)
            .min_width(380.0)
            .min_height(260.0)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .constrain_to(screen)
            .show(ctx, |ui| {
                note(
                    ui,
                    &t,
                    "Rules group related ports into one bundle wire. Higher layers override \
                     lower ones by name: preset, then user, then workspace.",
                );
                ui.add_space(4.0);
                let view_h = ui.available_height();
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        // what is left for the rule list above the import / export card
                        let list_h = (view_h - 330.0).max(160.0);
                        if ui.available_width() >= TWO_COLUMNS {
                            ui.columns(2, |c| {
                                // columns justify by default, which spreads wrapped text apart
                                let plain = Layout::top_down(Align::Min);
                                c[0].with_layout(plain, |ui| {
                                    self.editor_rules(ui, &t, list_h, &mut out);
                                    self.editor_io(ui, &t, &mut out);
                                });
                                c[1].with_layout(plain, |ui| {
                                    self.editor_form(ui, &t, &mut out);
                                    self.editor_preview(ui, &t);
                                });
                            });
                        } else {
                            self.editor_rules(ui, &t, 220.0, &mut out);
                            self.editor_form(ui, &t, &mut out);
                            self.editor_preview(ui, &t);
                            self.editor_io(ui, &t, &mut out);
                        }
                    });
            });
        if !open {
            self.editor_open = false;
        }
        if let Some(f) = out.load {
            self.form = f;
        }
        if let Some(a) = out.action {
            let reset = matches!(a, EditorAction::Add(..) | EditorAction::Edit(..));
            self.import_failed = matches!(a, EditorAction::Import(..));
            if self.editor_action(a).is_ok() && reset {
                self.form = RuleForm {
                    layer: self.form.layer,
                    ..RuleForm::default()
                };
            }
        }
    }

    fn editor_rules(&self, ui: &mut Ui, t: &Theme, list_h: f32, out: &mut EditorOut) {
        section(ui, t, "Rules", |ui| {
            // the list scrolls on its own so that import / export stays in view below it
            egui::ScrollArea::vertical()
                .id_salt("rule_list")
                .max_height(list_h)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    // custom layers first: they are what the user edits
                    let rows = self.editor.rows();
                    let mine = rows.iter().filter(|r| r.layer != Layer::Preset);
                    let presets = rows.iter().filter(|r| r.layer == Layer::Preset);
                    for (i, row) in mine.chain(presets).enumerate() {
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
                        self.rule_row(ui, t, row, out);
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
        let editing = self.form.editing == Some(row.index) && self.form.layer == row.layer;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 38.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                if row.layer == Layer::Preset {
                    if rule_button(ui, "Copy to user", format!("copy {name} to user")) {
                        out.action = Some(EditorAction::CopyToUser(name.clone()));
                    }
                } else {
                    if rule_button(ui, "Delete", format!("delete {layer} {name}")) {
                        out.action = Some(EditorAction::Delete(row.layer, row.index));
                    }
                    if rule_button(ui, "Edit", format!("edit {layer} {name}")) {
                        out.load = Some(RuleForm::load(row.layer, Some(row.index), &row.rule));
                    }
                }
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                if editing {
                    ui.painter()
                        .rect_filled(r, CornerRadius::same(7), tint(t, t.select, 0.2));
                }
                let muted = shadow.is_some();
                clipped_text(
                    ui,
                    pos2(r.left() + 6.0, r.top() + 10.0),
                    Align2::LEFT_CENTER,
                    &name,
                    FontId::new(13.0, semibold(ui.ctx())),
                    if muted { dim(t) } else { color(t.text) },
                    r.width() - 10.0,
                );
                let sub = format!(
                    "{layer} · at least {} signals{}",
                    row.rule.min_members,
                    shadow
                        .as_ref()
                        .map(|s| format!(" · {s}"))
                        .unwrap_or_default()
                );
                clipped_text(
                    ui,
                    pos2(r.left() + 6.0, r.top() + 27.0),
                    Align2::LEFT_CENTER,
                    &sub,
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

    fn editor_form(&mut self, ui: &mut Ui, t: &Theme, out: &mut EditorOut) {
        let editing = self.form.editing.is_some();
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
                        |ui: &mut Ui, label: &str, v: &mut String, hint: &str, code: bool| {
                            ui.label(RichText::new(label).size(12.0).color(dim(t)));
                            let mut e = egui::TextEdit::singleline(v)
                                .id_salt(label)
                                .hint_text(hint)
                                .margin(Margin::symmetric(8, 5))
                                .desired_width(field_w - 16.0);
                            if code {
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
            if let Some(e) = &draft_err {
                let c = ui.visuals().error_fg_color;
                message(ui, t, format!("error: {e}"), c);
            } else if !self.import_failed
                && let Some(e) = &self.editor.error
            {
                let c = ui.visuals().error_fg_color;
                message(ui, t, format!("error: {e}"), c);
            }
            for w in &self.editor.warnings {
                let c = ui.visuals().warn_fg_color;
                message(ui, t, format!("warning: {w}"), c);
            }
            ui.horizontal(|ui| {
                let label = if editing { "Update rule" } else { "Add rule" };
                let ready = !self.form.is_blank();
                if primary_button(ui, t, label, ready).clicked() {
                    let d = self.form.draft();
                    out.action = Some(match self.form.editing {
                        Some(i) => EditorAction::Edit(self.form.layer, i, d),
                        None => EditorAction::Add(self.form.layer, d),
                    });
                }
                if ui.button("Clear form").clicked() {
                    self.form = RuleForm {
                        layer: self.form.layer,
                        ..RuleForm::default()
                    };
                }
            });
        });
    }

    fn editor_preview(&self, ui: &mut Ui, t: &Theme) {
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
                    ui.add(
                        egui::Label::new(
                            RichText::new(b.members.join("  ")).monospace().size(11.0),
                        )
                        .wrap(),
                    );
                });
            }
        });
    }

    fn editor_io(&mut self, ui: &mut Ui, t: &Theme, out: &mut EditorOut) {
        section(ui, t, "Import / export TOML", |ui| {
            note(
                ui,
                t,
                "Paste rules to import them, or export a layer to copy it.",
            );
            egui::ScrollArea::vertical()
                .id_salt("toml_scroll")
                .max_height(100.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.import_text)
                            .id_salt("toml_text")
                            .code_editor()
                            .hint_text("[[bundle]]\nname = \"…\"")
                            .desired_rows(5)
                            .desired_width(f32::INFINITY),
                    );
                });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Export user").clicked() {
                    self.import_text = self.editor.export(Layer::User);
                }
                if ui.button("Export workspace").clicked() {
                    self.import_text = self.editor.export(Layer::Workspace);
                }
                if ui.button("Import to user").clicked() {
                    out.action = Some(EditorAction::Import(Layer::User, self.import_text.clone()));
                }
                if ui.button("Import to workspace").clicked() {
                    out.action = Some(EditorAction::Import(
                        Layer::Workspace,
                        self.import_text.clone(),
                    ));
                }
            });
            if self.import_failed
                && let Some(e) = &self.editor.error
            {
                let c = ui.visuals().error_fg_color;
                message(ui, t, format!("error: {e}"), c);
            }
            if let Some(p) = &self.editor.user_path {
                note(ui, t, format!("user file: {}", p.display()));
            }
            if let Some(p) = &self.editor.workspace_path {
                note(ui, t, format!("workspace file: {}", p.display()));
            }
        });
    }
}
