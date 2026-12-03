//! Chrome around the canvas: top bar with breadcrumb and menu, status bar, hierarchy tree, info
//! panel and the floating canvas controls.

use egui::text::LayoutJob;
use egui::{
    Align, Align2, CornerRadius, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, TextFormat, Ui, UiBuilder, WidgetInfo, WidgetType, pos2, vec2,
};
use rtlv_render::Theme;
use rtlv_scene::{InfoKind, summarize_param};

use super::{App, Cmd, Out};
use crate::canvas::{CanvasCmd, CanvasEvent};
use crate::state::{Action, BuildState, NodePath, ThemePref, filter_matches};
use crate::theme::{color, semibold};
use crate::widgets::{
    Icon, LongText, caption, card, chip, clipped_text, dim, elide, icon_button, paint_icon,
    primary_button, row, section, strip_type_hashes, strong, tint,
};

const ROW_H: f32 = 27.0;
const INDENT: f32 = 15.0;

/// Top / status bar frame.
pub(super) fn bar_frame(t: &Theme, v: i8) -> Frame {
    Frame::new()
        .fill(color(t.surface))
        .inner_margin(Margin::symmetric(14, v))
}

/// Side and bottom panel frame.
pub(super) fn side_frame(t: &Theme) -> Frame {
    Frame::new()
        .fill(color(t.surface))
        .inner_margin(Margin::symmetric(12, 10))
}

impl App {
    // ------------------------------------------------------------ top bar

    pub(super) fn top_bar(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        self.title_drag_area(ui);
        ui.horizontal(|ui| {
            ui.set_height(30.0);
            // mark
            let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(6), color(t.select));
            for (a, b) in [((6.0, 8.0), (16.0, 8.0)), ((6.0, 14.0), (12.0, 14.0))] {
                p.line_segment(
                    [r.min + vec2(a.0, a.1), r.min + vec2(b.0, b.1)],
                    Stroke::new(2.0, color(t.surface)),
                );
            }
            ui.label(strong(ui, "rtlv", 15.5));
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.window_buttons(ui);
                self.menu(ui, out);
                if self.search_button(ui) {
                    out.actions.push(Action::OpenSearch);
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt("crumbs")
                        .stick_to_right(true)
                        .show(ui, |ui| ui.horizontal(|ui| self.breadcrumbs(ui, out)));
                });
            });
        });
    }

    fn search_button(&self, ui: &mut Ui) -> bool {
        let t = &self.theme;
        let w = if ui.available_width() > 520.0 {
            250.0
        } else {
            150.0
        };
        let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
        let hot = ui.ctx().animate_bool(resp.id, resp.hovered());
        let edge = color(crate::theme::mix(t.border, t.hover, hot * 0.8));
        ui.painter().rect(
            r,
            CornerRadius::same(9),
            color(t.bg),
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        let icon = Rect::from_center_size(pos2(r.left() + 17.0, r.center().y), vec2(14.0, 14.0));
        paint_icon(ui.painter(), icon, Icon::Search, dim(t));
        ui.painter().text(
            pos2(r.left() + 31.0, r.center().y),
            Align2::LEFT_CENTER,
            "Search…",
            FontId::proportional(13.0),
            dim(t),
        );
        ui.painter().text(
            pos2(r.right() - 10.0, r.center().y),
            Align2::RIGHT_CENTER,
            "Ctrl K",
            FontId::proportional(11.0),
            dim(t),
        );
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Search (Ctrl+K)"));
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }

    fn menu(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        ui.menu_button("View", |ui| {
            ui.set_min_width(230.0);
            caption(ui, t, "Theme");
            ui.horizontal(|ui| {
                for p in ThemePref::ALL {
                    if ui
                        .selectable_label(self.state.session.theme == p, p.label())
                        .clicked()
                    {
                        out.actions.push(Action::SetTheme(p));
                    }
                }
            });
            ui.separator();
            caption(ui, t, "Diagram");
            let mut raw = self.state.session.raw;
            if ui.checkbox(&mut raw, "Raw (no bundling)").clicked() {
                out.actions.push(Action::ToggleRaw);
            }
            let mut g = self.state.session.show_globals;
            if ui.checkbox(&mut g, "Show global nets").clicked() {
                out.actions.push(Action::ToggleGlobals);
            }
            let mut h = self.state.session.show_hud;
            if ui.checkbox(&mut h, "HUD").clicked() {
                out.actions.push(Action::ToggleHud);
            }
            ui.separator();
            let item = |ui: &mut Ui, text: &str, key: &str| {
                let r = ui.add(
                    egui::Button::new(text)
                        .shortcut_text(RichText::new(key).color(dim(t)))
                        .frame(false)
                        .min_size(vec2(222.0, 26.0)),
                );
                r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, text));
                if r.clicked() {
                    ui.close_menu();
                }
                r.clicked()
            };
            if item(ui, "Expand all bundles", "") {
                out.expand_all = true;
            }
            if item(ui, "Collapse all bundles", "") {
                out.actions.push(Action::CollapseAllBundles);
            }
            if item(ui, "Convention editor", "") {
                out.toggle_editor = true;
            }
            ui.separator();
            if item(ui, "Undo layout change", "Ctrl Z") {
                out.cmds.push(Cmd::UndoLayout);
            }
            if item(ui, "Reset layout", "") {
                out.cmds.push(Cmd::ResetLayout);
            }
            ui.separator();
            if item(ui, "Fit to window", "F") {
                out.canvas.push(CanvasCmd::Fit);
            }
            if item(ui, "Fullscreen", "F11") {
                out.toggle_fullscreen = true;
            }
        });
    }

    fn breadcrumbs(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        let focus = self.state.focus();
        if icon_button(ui, t, Icon::Up, "Up", 28.0, !focus.is_empty()).clicked() {
            out.actions.push(Action::Up);
        }
        ui.add_space(2.0);
        ui.spacing_mut().item_spacing.x = 2.0;
        for depth in 0..=focus.len() {
            let name = self.node_name(&focus[..depth].to_vec());
            if depth > 0 {
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 20.0), Sense::hover());
                paint_icon(ui.painter(), r, Icon::ChevronRight, dim(t));
            }
            let last = depth == focus.len();
            let text = if last {
                strong(ui, &name, 13.5)
            } else {
                RichText::new(&name).color(dim(t))
            };
            let r = ui.add(
                egui::Button::new(text)
                    .fill(if last {
                        color(t.surface_alt)
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .sense(if last { Sense::hover() } else { Sense::click() }),
            );
            r.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, !last, format!("breadcrumb {name}"))
            });
            if r.clicked() {
                out.actions.push(Action::Breadcrumb(depth));
            }
        }
        if let Some(sel) = self.state.selection() {
            ui.add_space(10.0);
            if primary_button(ui, t, "Dive", true).clicked() {
                out.actions.push(Action::Dive(sel.clone()));
            }
        }
    }

    pub(super) fn status_bar(&self, ui: &mut Ui) {
        let t = &self.theme;
        ui.horizontal(|ui| {
            let b = match &self.state.build {
                BuildState::Idle => "no design".to_owned(),
                BuildState::Running(m) => format!("working: {m}"),
                BuildState::Ready(_) => self
                    .build_summary
                    .clone()
                    .unwrap_or_else(|| "ready".to_owned()),
                BuildState::Failed { .. } => "build failed".to_owned(),
            };
            ui.label(RichText::new(elide(&b, 90)).size(11.5).color(dim(t)));
            if let Some(n) = self.layout.error.as_ref().or(self.notice.as_ref()) {
                ui.separator();
                let c = if self.layout.error.is_some() {
                    ui.visuals().warn_fg_color
                } else {
                    color(t.text)
                };
                ui.label(RichText::new(elide(n, 110)).size(11.5).color(c))
                    .on_hover_text(n);
            }
            if self.state.session.show_hud {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("HUD: {}", self.canvas.hud()))
                            .size(11.5)
                            .color(dim(t)),
                    );
                });
            }
        });
    }

    // ------------------------------------------------------------ centre

    pub(super) fn central(&mut self, ui: &mut Ui, out: &mut Out) -> Vec<CanvasEvent> {
        let t = self.theme.clone();
        let area = ui.max_rect();
        match &self.state.build {
            BuildState::Failed { message, diags } => {
                Frame::new().inner_margin(Margin::same(24)).show(ui, |ui| {
                    card(ui, &t, |ui| {
                        let rt = strong(ui, "Build failed", 18.0);
                        ui.label(rt);
                        ui.label(RichText::new(message).color(ui.visuals().error_fg_color));
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for d in diags {
                                let c = match d.severity.as_str() {
                                    "error" => ui.visuals().error_fg_color,
                                    "warning" => ui.visuals().warn_fg_color,
                                    _ => dim(&t),
                                };
                                ui.label(RichText::new(&d.text).color(c).monospace());
                            }
                        });
                    });
                });
                Vec::new()
            }
            BuildState::Running(m) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(area.height() * 0.4);
                    ui.add(egui::Spinner::new().size(28.0).color(color(t.select)));
                    ui.add_space(8.0);
                    ui.label(RichText::new(m).color(dim(&t)));
                });
                Vec::new()
            }
            BuildState::Idle => {
                ui.vertical_centered(|ui| {
                    ui.add_space(area.height() * 0.4);
                    let rt = strong(ui, "No design open", 18.0);
                    ui.label(rt);
                    ui.label(RichText::new(crate::cli::USAGE).monospace().color(dim(&t)));
                });
                self.canvas.show(ui)
            }
            BuildState::Ready(_) => {
                let events = self.canvas.show(ui);
                self.canvas_controls(ui, area, out);
                self.layout_controls(ui, area, out);
                if self.dialog.is_none() {
                    self.selection_bar(ui, area, out);
                }
                events
            }
        }
    }

    /// Floating zoom / navigation cluster (bottom right) and gesture hint (bottom left).
    fn canvas_controls(&self, ui: &mut Ui, area: Rect, out: &mut Out) {
        let t = &self.theme;
        let size = vec2(196.0, 38.0);
        let rect = Rect::from_min_size(area.right_bottom() - size - vec2(14.0, 14.0), size);
        // swallow clicks in the gaps so they do not reach the canvas underneath
        ui.interact(
            rect,
            ui.id().with("canvas_controls"),
            Sense::click_and_drag(),
        );
        let painter = ui.painter();
        painter.add(
            ui.visuals()
                .popup_shadow
                .as_shape(rect, CornerRadius::same(12)),
        );
        painter.rect(
            rect,
            CornerRadius::same(12),
            color(t.surface),
            Stroke::new(1.0, color(t.border)),
            StrokeKind::Inside,
        );
        ui.allocate_new_ui(UiBuilder::new().max_rect(rect.shrink(4.0)), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if icon_button(ui, t, Icon::Minus, "Zoom out (-)", 30.0, true).clicked() {
                    out.canvas.push(CanvasCmd::ZoomOut);
                }
                let pct = self
                    .canvas
                    .view_info()
                    .map_or_else(|| "—".to_owned(), |v| format!("{:.0}%", v.zoom * 100.0));
                let (r, resp) = ui.allocate_exact_size(vec2(52.0, 30.0), Sense::click());
                if resp.hovered() {
                    ui.painter()
                        .rect_filled(r, CornerRadius::same(8), tint(t, t.hover, 0.18));
                }
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    pct,
                    FontId::proportional(12.5),
                    color(t.text),
                );
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Actual size"));
                if resp.on_hover_text("Actual size (0)").clicked() {
                    out.canvas.push(CanvasCmd::ActualSize);
                }
                if icon_button(ui, t, Icon::Plus, "Zoom in (+)", 30.0, true).clicked() {
                    out.canvas.push(CanvasCmd::ZoomIn);
                }
                let (r, _) = ui.allocate_exact_size(vec2(9.0, 22.0), Sense::hover());
                ui.painter()
                    .vline(r.center().x, r.y_range(), Stroke::new(1.0, color(t.border)));
                if icon_button(ui, t, Icon::Fit, "Fit to window (F)", 30.0, true).clicked() {
                    out.canvas.push(CanvasCmd::Fit);
                }
                if icon_button(ui, t, Icon::Fullscreen, "Fullscreen (F11)", 30.0, true).clicked() {
                    out.toggle_fullscreen = true;
                }
            });
        });
        if area.width() > 640.0 {
            let cropped = self.canvas.view_info().is_some_and(|v| v.cropped);
            let hint = if cropped {
                "Large module, shown at readable size: drag to pan  ·  F shows all"
            } else {
                "Drag a block to move it  ·  Shift-drag selects signals  ·  F fit"
            };
            let ink = if cropped { color(t.text) } else { dim(t) };
            let g = ui
                .painter()
                .layout_no_wrap(hint.to_owned(), FontId::proportional(11.5), ink);
            let size = g.size() + vec2(20.0, 12.0);
            let r = Rect::from_min_size(
                pos2(area.left() + 14.0, area.bottom() - 14.0 - size.y),
                size,
            );
            if r.right() < rect.left() - 10.0 {
                ui.painter().rect_filled(
                    r,
                    CornerRadius::same(9),
                    color(t.surface).gamma_multiply(0.86),
                );
                ui.painter().galley(r.min + vec2(10.0, 6.0), g, ink);
                ui.interact(r, ui.id().with("canvas_hint"), Sense::hover())
                    .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, hint));
            }
        }
    }

    // ------------------------------------------------------------ tree

    pub(super) fn tree_panel(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        // keep the chosen panel width even while the content is narrow
        ui.set_min_width(ui.available_width());
        caption(ui, t, "Hierarchy");
        let mut f = self.state.filter.clone();
        if ui
            .add(
                egui::TextEdit::singleline(&mut f)
                    .hint_text("Filter instances")
                    .margin(Margin::symmetric(10, 6))
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            out.actions.push(Action::SetFilter(f));
        }
        ui.add_space(4.0);
        if self.service.is_none() {
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                self.tree_node(ui, &NodePath::new(), 0, out);
            });
    }

    /// Does the (loaded part of the) subtree below `p` contain a row matching the filter?
    fn subtree_matches(&self, p: &NodePath) -> bool {
        let f = &self.state.filter;
        let Some(Ok(rows)) = self.cache.children.get(p) else {
            return false;
        };
        rows.iter().any(|r| {
            let mut c = p.clone();
            c.push(r.inst);
            filter_matches(&r.name, f) || self.subtree_matches(&c)
        })
    }

    fn tree_node(&self, ui: &mut Ui, path: &NodePath, depth: usize, out: &mut Out) {
        let t = &self.theme;
        let name = self.node_name(path);
        let filtering = !self.state.filter.is_empty();
        if filtering
            && !path.is_empty()
            && !filter_matches(&name, &self.state.filter)
            && !self.subtree_matches(path)
        {
            return;
        }
        let expanded = path.is_empty()
            || self.state.is_expanded(path)
            || (filtering && self.subtree_matches(path));
        let selected = self.state.selection() == Some(path)
            || (path.is_empty()
                && self.state.selection().is_none()
                && self.state.focus().is_empty());
        let unresolved = if path.is_empty() {
            None
        } else {
            let parent = path[..path.len() - 1].to_vec();
            self.cache
                .children
                .get(&parent)
                .and_then(|r| r.as_ref().ok())
                .and_then(|rows| rows.iter().find(|r| r.inst == path[path.len() - 1]))
                .filter(|r| !r.resolved)
                .map(|r| r.def_name.clone().unwrap_or_default())
        };
        let label = match &unresolved {
            Some(def) => format!("{name} (unresolved {def})"),
            None => name.clone(),
        };
        let (rect, resp) = row(ui, t, ROW_H, selected, label.clone());
        let x = rect.left() + 6.0 + depth as f32 * INDENT;
        let mut toggled = false;
        if !path.is_empty() && unresolved.is_none() {
            let hit = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(20.0, ROW_H));
            let r = ui.interact(hit, resp.id.with("arrow"), Sense::click());
            let icon = if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let c = if r.hovered() { color(t.text) } else { dim(t) };
            paint_icon(ui.painter(), hit, icon, c);
            r.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, true, format!("toggle {name}"))
            });
            if r.clicked() {
                toggled = true;
                out.actions.push(Action::ToggleExpand(path.clone()));
            }
        }
        // module marker: filled for the focus module
        let m = Rect::from_center_size(pos2(x + 25.0, rect.center().y), vec2(8.0, 8.0));
        let mc = if unresolved.is_some() {
            ui.visuals().warn_fg_color
        } else {
            color(t.accent[depth % t.accent.len()])
        };
        if path == self.state.focus() {
            ui.painter().rect_filled(m, CornerRadius::same(2), mc);
        } else {
            ui.painter().rect_stroke(
                m,
                CornerRadius::same(2),
                Stroke::new(1.4, mc),
                StrokeKind::Inside,
            );
        }
        let font = if path == self.state.focus() {
            FontId::new(13.5, semibold(ui.ctx()))
        } else {
            FontId::proportional(13.5)
        };
        let tc = if unresolved.is_some() {
            dim(t)
        } else {
            color(t.text)
        };
        clipped_text(
            ui,
            pos2(x + 36.0, rect.center().y),
            Align2::LEFT_CENTER,
            &label,
            font,
            tc,
            rect.right() - x - 42.0,
        );
        if !toggled {
            if resp.double_clicked() {
                out.actions.push(Action::Dive(path.clone()));
            } else if resp.clicked() {
                out.actions.push(Action::Reveal(path.clone()));
            }
        }
        if !expanded || unresolved.is_some() {
            return;
        }
        let note = |ui: &mut Ui, text: &str| {
            ui.horizontal(|ui| {
                ui.add_space((depth + 1) as f32 * INDENT + 42.0);
                ui.label(RichText::new(text).size(12.0).color(dim(t)));
            });
        };
        match self.cache.children.get(path) {
            None => out.want_children.push(path.clone()),
            Some(Err(e)) => note(ui, e),
            Some(Ok(rows)) => {
                if rows.is_empty() {
                    note(ui, "(no children)");
                }
                for r in rows {
                    let mut c = path.clone();
                    c.push(r.inst);
                    self.tree_node(ui, &c, depth + 1, out);
                }
            }
        }
    }

    // ------------------------------------------------------------ info

    /// A path or similar token that may be longer than the panel is wide.
    fn long_path(
        &self,
        ui: &mut Ui,
        out: &mut Out,
        what: &str,
        prefix: &str,
        full: &str,
        copy: bool,
    ) {
        let t = &self.theme;
        let room = ((ui.available_width() / 7.0) as usize).max(20);
        let style = |s: String| RichText::new(s).size(12.0).color(dim(t));
        if full.chars().count() + prefix.len() <= room * 2 {
            ui.add(egui::Label::new(style(format!("{prefix}{full}"))).wrap());
            return;
        }
        let key = format!("{}:{what}", crate::app::path_key(&self.info_path()));
        let long = LongText {
            what,
            full,
            open: self.expanded_text.contains(&key),
        };
        ui.add(egui::Label::new(style(format!("{prefix}{}", elide(full, room)))).truncate());
        let c = ui.horizontal(|ui| long.buttons(ui, copy)).inner;
        if c.toggle {
            out.cmds.push(Cmd::ToggleText(key));
        }
        if c.copy {
            out.actions.push(Action::Copy(full.to_owned()));
        }
        long.body(ui, t);
    }

    /// One parameter: name and value on a line when both fit, else on two; long values are
    /// summarized with buttons to unfold and copy them. Every row is sized beforehand, so that
    /// nothing in it can push the panel wider.
    fn param_row(&self, ui: &mut Ui, out: &mut Out, name: &str, value: &str, overridden: bool) {
        let t = &self.theme;
        let avail = ui.available_width();
        let glyph =
            ui.fonts(|f| f.glyph_width(&egui::TextStyle::Monospace.resolve(ui.style()), 'm'));
        // the width of the "override" chip and the gap before it
        let tag = if overridden { 72.0 } else { 0.0 };
        let fits = |px: f32| ((px / glyph) as usize).max(8);
        let shown = strip_type_hashes(value);
        let mut short = summarize_param(&shown);
        if short.chars().count() > fits(avail - tag) {
            short = elide(&short, fits(avail - tag));
        }
        let key = format!("{}:param {name}", crate::app::path_key(&self.info_path()));
        let what = format!("parameter {}", elide(name, 40));
        let long = (short != shown).then(|| LongText {
            what: &what,
            full: &shown,
            open: self.expanded_text.contains(&key),
        });
        let label = elide(name, fits(avail));
        let one_line = (label.chars().count() + short.chars().count()) as f32 * glyph
            + tag
            + ui.spacing().item_spacing.x * 2.0
            <= avail;
        let name_ui = |ui: &mut Ui| {
            ui.add(egui::Label::new(RichText::new(&label).monospace().color(dim(t))).truncate())
                .on_hover_text(elide(name, 200));
        };
        let value_ui = |ui: &mut Ui| {
            let mut v = RichText::new(&short).monospace();
            if overridden {
                v = v.color(ui.visuals().hyperlink_color);
            }
            ui.add(egui::Label::new(v).wrap_mode(egui::TextWrapMode::Extend));
            if overridden {
                chip(ui, t, "override", t.accent[0]);
            }
        };
        if one_line {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(&label).monospace().color(dim(t)))
                        .wrap_mode(egui::TextWrapMode::Extend),
                )
                .on_hover_text(elide(name, 200));
                value_ui(ui);
            });
        } else {
            name_ui(ui);
            ui.horizontal(value_ui);
        }
        if let Some(l) = &long {
            let c = ui.horizontal(|ui| l.buttons(ui, true)).inner;
            if c.toggle {
                out.cmds.push(Cmd::ToggleText(key));
            }
            if c.copy {
                out.actions.push(Action::Copy(value.to_owned()));
            }
            l.body(ui, t);
        }
    }

    pub(super) fn info_panel(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        ui.set_min_width(ui.available_width());
        caption(ui, t, "Info");
        let path = self
            .state
            .selection()
            .cloned()
            .unwrap_or_else(|| self.state.focus().clone());
        let Some(Some(info)) = self.cache.info.get(&path) else {
            ui.label(
                RichText::new(if self.service.is_some() {
                    "loading…"
                } else {
                    "no design"
                })
                .color(dim(t)),
            );
            return;
        };
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let kind = match info.kind {
                    InfoKind::Module => "module",
                    _ => "item",
                };
                let rt = strong(ui, elide(&info.name, 60), 19.0);
                ui.add(egui::Label::new(rt).wrap());
                let def = format!("{kind}: {}", elide(&info.def_name, 26));
                ui.horizontal(|ui| {
                    chip(ui, t, &def, t.accent[0]).on_hover_text(&info.def_name);
                });
                if info.unresolved {
                    ui.horizontal(|ui| chip(ui, t, "unresolved module", t.accent[4]));
                }
                self.long_path(
                    ui,
                    out,
                    "instance path",
                    "path: ",
                    &info.instance_path,
                    true,
                );
                ui.add_space(4.0);
                self.suggestions_section(ui, out);
                if !info.source_file.is_empty() {
                    let loc = format!("{}:{}", info.source_file, info.line);
                    section(ui, t, "Source", |ui| {
                        // "Copy location" below copies it
                        self.long_path(ui, out, "source path", "", &loc, false);
                        let b = ui.add(egui::Button::new("Copy location").small());
                        b.widget_info(|| {
                            WidgetInfo::labeled(WidgetType::Button, true, "Copy source location")
                        });
                        if b.clicked() {
                            out.actions.push(Action::Copy(loc.clone()));
                        }
                    });
                }
                if !info.params.is_empty() {
                    section(ui, t, "Parameters", |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for (n, v, overridden) in &info.params {
                            self.param_row(ui, out, n, v, *overridden);
                        }
                    });
                }
                let flags = self.flags_for(&path);
                if !flags.is_empty() {
                    section(ui, t, "Connection warnings", |ui| {
                        for f in flags {
                            let c = ui.visuals().warn_fg_color;
                            let r = ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "[!] expression not traced: port {} ({}: {}) {}:{}",
                                        elide(&f.port, 40),
                                        f.kind,
                                        elide(&f.text, 80),
                                        elide(&f.file, 40),
                                        f.line
                                    ))
                                    .size(12.0)
                                    .color(c),
                                )
                                .wrap(),
                            );
                            r.on_hover_text(
                                "The connection expression could not be mapped to nets; \
                                 signal traces stop at this pin.",
                            );
                        }
                    });
                }
                if let Some(b) = self.bundles_for(&path)
                    && !b.bundles.is_empty()
                {
                    let title = format!("Bundles ({})", b.bundles.len());
                    section(ui, t, &title, |ui| {
                        for pb in &b.bundles {
                            let k = (b.module_key.clone(), pb.key.clone());
                            let open = self.state.session.bundle_expanded.contains(&k);
                            ui.horizontal(|ui| {
                                let icon = if open {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                };
                                let name = format!("toggle bundle {}", pb.key);
                                if icon_button(ui, t, icon, &name, 22.0, true).clicked() {
                                    out.actions
                                        .push(Action::ToggleBundle(k.0.clone(), k.1.clone()));
                                }
                                let mut job = LayoutJob::default();
                                job.append(
                                    &elide(&pb.name, 40),
                                    0.0,
                                    text_format(13.0, color(t.text)),
                                );
                                job.append(
                                    &format!(
                                        "  {} · {} · {} signals{}",
                                        elide(&strip_type_hashes(&pb.kind), 30),
                                        pb.role,
                                        pb.members.len(),
                                        if pb.incomplete { " · incomplete" } else { "" }
                                    ),
                                    0.0,
                                    text_format(11.5, dim(t)),
                                );
                                ui.add(egui::Label::new(job).wrap())
                                    .on_hover_text(pb.members.join(", "));
                            });
                        }
                    });
                }
                if !info.ports.is_empty() {
                    let title = format!("Ports ({})", info.ports.len());
                    section(ui, t, &title, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for g in &info.ports {
                            let warned = flags
                                .iter()
                                .any(|f| f.port == g.name || g.members.contains(&f.port));
                            let warned_job = |ui: &Ui, name: usize| {
                                port_job(
                                    ui,
                                    t,
                                    warned,
                                    &g.dir.to_string(),
                                    &elide(&g.name, name),
                                    &format!("[{}]", g.width),
                                )
                            };
                            if g.members.is_empty() {
                                ui.add(egui::Label::new(warned_job(ui, 80)).truncate())
                                    .on_hover_text(&g.name);
                                continue;
                            }
                            // a folding header never truncates: size its text to the panel
                            let room = ui.available_width() - ui.spacing().indent - 18.0;
                            let kind = format!(" {}", elide(&strip_type_hashes(&g.kind), 14));
                            let mut chars = 40;
                            let job = loop {
                                let mut job = warned_job(ui, chars);
                                job.append(&kind, 0.0, text_format(11.5, dim(t)));
                                let wide = ui.fonts(|f| f.layout_job(job.clone())).size().x;
                                if wide <= room || chars <= 6 {
                                    break job;
                                }
                                chars -= 2;
                            };
                            egui::CollapsingHeader::new(job)
                                .id_salt(&g.name)
                                .show(ui, |ui| {
                                    for m in &g.members {
                                        ui.add(
                                            egui::Label::new(RichText::new(m).monospace())
                                                .truncate(),
                                        );
                                    }
                                })
                                .header_response
                                .on_hover_text(&g.name);
                        }
                    });
                }
                section(ui, t, "Module", |ui| {
                    let line = |ui: &mut Ui, s: String| {
                        ui.add(egui::Label::new(RichText::new(s).size(12.0).color(dim(t))).wrap());
                    };
                    line(ui, format!("children: {}", info.child_count));
                    if !info.module_key_hex.is_empty() {
                        line(
                            ui,
                            format!(
                                "key: {}",
                                &info.module_key_hex[..16.min(info.module_key_hex.len())]
                            ),
                        );
                    }
                    if let Some(s) = &self.build_summary {
                        line(ui, format!("build: {s}"));
                    }
                    if !info.detail.is_empty() {
                        line(ui, elide(&strip_type_hashes(&info.detail), 300));
                    }
                });
            });
    }
}

fn text_format(size: f32, c: egui::Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::proportional(size),
        color: c,
        valign: Align::Center,
        ..Default::default()
    }
}

/// `[!] input name [8]` with the direction and width de-emphasised.
fn port_job(ui: &Ui, t: &Theme, warned: bool, dir: &str, name: &str, width: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    if warned {
        job.append("[!] ", 0.0, text_format(12.0, ui.visuals().warn_fg_color));
    }
    let dc = match dir {
        "input" | "in" => t.accent[1],
        "output" | "out" => t.accent[3],
        _ => t.accent[6],
    };
    job.append(dir, 0.0, text_format(11.0, color(dc)));
    job.append(&format!(" {name}"), 0.0, text_format(13.0, color(t.text)));
    job.append(&format!(" {width}"), 0.0, text_format(11.5, dim(t)));
    job
}
