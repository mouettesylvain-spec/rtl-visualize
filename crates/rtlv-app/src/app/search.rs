//! Ctrl+K command palette.

use egui::{Align2, CornerRadius, FontId, Frame, Margin, RichText, Stroke, pos2, vec2};

use super::{App, Out};
use crate::state::Action;
use crate::theme::color;
use crate::widgets::{clipped_text, dim, row};

impl App {
    pub(super) fn search_palette(&self, ctx: &egui::Context, out: &mut Out) {
        let t = &self.theme;
        let s = &self.state.search;
        let screen = ctx.screen_rect();
        let width = (screen.width() - 80.0).min(600.0);
        let area = egui::Modal::default_area(egui::Id::new("search_palette")).anchor(
            Align2::CENTER_TOP,
            [0.0, (screen.height() * 0.12).min(110.0)],
        );
        let modal = egui::Modal::new(egui::Id::new("search_palette"))
            .area(area)
            .backdrop_color(egui::Color32::from_black_alpha(if t.light > 0.5 {
                70
            } else {
                140
            }))
            .frame(
                Frame::window(&ctx.style())
                    .inner_margin(Margin::same(12))
                    .corner_radius(CornerRadius::same(14)),
            );
        let r = modal.show(ctx, |ui| {
            ui.set_width(width);
            let mut q = s.query.clone();
            let r = ui.add(
                egui::TextEdit::singleline(&mut q)
                    .hint_text("Search instances, modules, ports, nets…")
                    .font(FontId::proportional(17.0))
                    .margin(Margin::symmetric(12, 10))
                    .desired_width(f32::INFINITY)
                    .id(egui::Id::new("search_input")),
            );
            if !r.has_focus() {
                r.request_focus();
            }
            if r.changed() {
                out.actions.push(Action::SetSearchQuery(q));
            }
            if s.results.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(if s.query.is_empty() {
                        "Type to search the design."
                    } else {
                        "No match."
                    })
                    .color(dim(t)),
                );
            }
            egui::ScrollArea::vertical()
                .max_height((screen.height() * 0.5).min(380.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (i, e) in s.results.iter().enumerate() {
                        let label = format!("{}  [{}]", e.label, e.kind);
                        let (rect, resp) = row(ui, t, 32.0, i == s.sel, label);
                        let accent = match e.kind.as_str() {
                            "instance" => t.accent[0],
                            "module" => t.accent[6],
                            "port" => t.accent[1],
                            _ => t.accent[3],
                        };
                        let pill = egui::Rect::from_min_size(
                            pos2(rect.left() + 12.0, rect.center().y - 9.0),
                            vec2(66.0, 18.0),
                        );
                        ui.painter().rect_filled(
                            pill,
                            CornerRadius::same(9),
                            crate::widgets::tint(t, accent, 0.16),
                        );
                        ui.painter().text(
                            pill.center(),
                            Align2::CENTER_CENTER,
                            &e.kind,
                            FontId::proportional(11.0),
                            color(accent),
                        );
                        clipped_text(
                            ui,
                            pos2(pill.right() + 12.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            &e.label,
                            FontId::monospace(12.0),
                            color(t.text),
                            rect.right() - pill.right() - 22.0,
                        );
                        if i == s.sel
                            && ui.input(|i| {
                                i.key_down(egui::Key::ArrowDown) || i.key_down(egui::Key::ArrowUp)
                            })
                        {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            out.actions
                                .push(Action::SearchMove(i as i32 - s.sel as i32));
                            out.actions.push(Action::SearchAccept);
                        }
                    }
                });
            ui.add_space(2.0);
            let (line, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().hline(
                line.x_range(),
                line.center().y,
                Stroke::new(1.0, color(t.border)),
            );
            ui.label(
                RichText::new("↑↓ select   ·   Enter jump   ·   Esc close")
                    .size(11.5)
                    .color(dim(t)),
            );
        });
        if r.backdrop_response.clicked() {
            out.actions.push(Action::CloseSearch);
        }
    }
}
