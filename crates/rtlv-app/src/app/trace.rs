//! The signal trace panel: what is traced, who drives it and who reads it. Stays open while the
//! user follows its rows around the hierarchy.

use egui::{
    Align, Align2, CornerRadius, FontId, Layout, RichText, Sense, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use rtlv_render::Theme;

use super::{App, Out};
use crate::pipeline::{RowRole, TraceRow};
use crate::state::Action;
use crate::theme::color;
use crate::widgets::{Icon, chip, clipped_text, dim, elide, icon_button, row, strong};

const ROW_H: f32 = 38.0;
/// Short downstream lists start open.
const SHOWN_DOWNSTREAM: usize = 12;
/// Below this width drivers and loads stack instead of sitting side by side.
const TWO_COLUMNS: f32 = 600.0;

fn role_name(r: RowRole) -> &'static str {
    match r {
        RowRole::Driver => "driver",
        RowRole::Load => "load",
        RowRole::Unresolved => "unresolved",
    }
}

/// Accessible text of one endpoint row.
pub fn row_label(r: &TraceRow) -> String {
    let loc = if r.file.is_empty() {
        String::new()
    } else {
        format!("  {}:{}", r.file, r.line)
    };
    format!("{}  {} {}{loc}", role_name(r.role), r.label, r.bits)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl App {
    pub(super) fn trace_panel(&self, ui: &mut Ui, out: &mut Out) {
        let t = &self.theme;
        let Some(trace) = &self.trace else { return };
        // keep the chosen height while loading or when the lists are short
        ui.set_min_height(ui.available_height());
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter()
                .circle_filled(dot.center(), 5.0, color(t.highlight));
            let rt = strong(ui, "Signal trace", 15.0);
            ui.label(rt);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, t, Icon::Close, "Close trace", 28.0, true).clicked() {
                    out.close_trace = true;
                }
                for k in &trace.expand {
                    let open = self
                        .state
                        .session
                        .bundle_expanded
                        .contains(&(k.module.to_hex(), k.bundle.clone()));
                    let verb = if open { "Collapse" } else { "Expand" };
                    let label = if k.bundle.starts_with("dense:") {
                        format!("{verb} merged wires")
                    } else {
                        format!("{verb} bundle {}", k.bundle)
                    };
                    if ui.button(label).clicked() {
                        out.actions
                            .push(Action::ToggleBundle(k.module.to_hex(), k.bundle.clone()));
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    match &trace.result {
                        None => {
                            ui.spinner();
                            ui.label(RichText::new("tracing…").color(dim(t)));
                        }
                        Some(r) => {
                            ui.add(
                                egui::Label::new(RichText::new(&r.seed).monospace().size(13.0))
                                    .truncate(),
                            )
                            .on_hover_text(&r.seed);
                        }
                    }
                });
            });
        });
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Drivers set this signal, loads read it; the canvas lights its wires. Click a \
                     row to go there. The trace stays until you close it (× or Esc).",
                )
                .size(12.0)
                .color(dim(t)),
            )
            .wrap(),
        );
        let Some(r) = &trace.result else { return };
        if !r.members.is_empty() {
            egui::CollapsingHeader::new(format!("Signals in this wire ({})", r.members.len()))
                .id_salt(("members", trace.id.0))
                .default_open(r.members.len() <= 40)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("member_list")
                        .max_height(72.0)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for m in &r.members {
                                    ui.label(RichText::new(elide(m, 48)).monospace().size(11.5))
                                        .on_hover_text(m);
                                }
                            });
                        });
                });
        }
        if r.nets.len() > r.wired.len() && !r.wired.is_empty() {
            let mut on = trace.downstream;
            if ui
                .checkbox(
                    &mut on,
                    "Also highlight downstream through assigns and logic",
                )
                .on_hover_text(
                    "Off: only the wires of this signal. On: everything its value can reach.",
                )
                .changed()
            {
                out.trace_downstream = Some(on);
            }
        }
        let of = |role: Option<RowRole>, direct: bool| {
            r.rows
                .iter()
                .enumerate()
                .filter(move |(_, x)| x.direct == direct && role.is_none_or(|w| x.role == w))
        };
        if r.rows.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new(if r.what == "bundled wire" {
                    "A bundled wire is highlighted only. Expand the bundle, or click one of its \
                     pins, to list drivers and loads."
                } else {
                    "No drivers or loads found for this signal."
                })
                .color(dim(t)),
            );
            return;
        }
        ui.add_space(2.0);
        let rows = |ui: &mut Ui, role: Option<RowRole>, direct: bool, out: &mut Out| {
            for (i, x) in of(role, direct) {
                if trace_row(ui, t, x, trace.selected == Some(i)) {
                    out.trace_row = Some(i);
                }
            }
        };
        let group = |ui: &mut Ui, role: RowRole, title: &str, accent: [f32; 4], out: &mut Out| {
            let n = of(Some(role), true).count();
            ui.horizontal(|ui| {
                let rt = strong(ui, title, 12.5);
                ui.label(rt);
                chip(ui, t, &n.to_string(), accent);
            });
            if n == 0 {
                ui.label(
                    RichText::new(match role {
                        RowRole::Driver => "no logic or top-level input drives it directly",
                        _ => "no pin or top-level output reads it directly",
                    })
                    .size(12.0)
                    .color(dim(t)),
                );
            }
            rows(ui, Some(role), true, out);
        };
        egui::ScrollArea::vertical()
            .id_salt("trace_rows")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if ui.available_width() >= TWO_COLUMNS {
                    ui.columns(2, |c| {
                        group(&mut c[0], RowRole::Driver, "Drivers", t.accent[3], out);
                        group(&mut c[1], RowRole::Load, "Loads", t.accent[1], out);
                    });
                } else {
                    group(ui, RowRole::Driver, "Drivers", t.accent[3], out);
                    group(ui, RowRole::Load, "Loads", t.accent[1], out);
                }
                if of(Some(RowRole::Unresolved), true).count() > 0 {
                    group(
                        ui,
                        RowRole::Unresolved,
                        "Unresolved (direction unknown)",
                        t.accent[4],
                        out,
                    );
                }
                let further = of(None, false).count();
                if further > 0 {
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(format!(
                        "Further downstream, through assigns and logic ({further})"
                    ))
                    .id_salt("downstream")
                    .default_open(further <= SHOWN_DOWNSTREAM)
                    .show(ui, |ui| rows(ui, None, false, out));
                }
            });
    }
}

fn trace_row(ui: &mut Ui, t: &Theme, x: &TraceRow, selected: bool) -> bool {
    let (rect, resp) = row(ui, t, ROW_H, selected, row_label(x));
    if selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.5, color(t.select)),
            StrokeKind::Inside,
        );
    }
    let w = rect.width() - 20.0;
    // the end of a hierarchical path says the most: drop leading scopes until it fits
    let lead = if x.direct {
        String::new()
    } else {
        format!("{}  ", role_name(x.role))
    };
    let mut path = format!("{lead}{} {}", x.label, x.bits);
    let font = FontId::monospace(11.5);
    let measure = |ui: &Ui, s: &str| {
        ui.fonts(|f| f.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE))
            .size()
            .x
    };
    let mut rest = x.label.as_str();
    while measure(ui, &path) > w {
        let Some((_, tail)) = rest.split_once('.') else {
            break;
        };
        rest = tail;
        path = format!("{lead}…{rest} {}", x.bits);
    }
    clipped_text(
        ui,
        pos2(rect.left() + 12.0, rect.top() + 12.0),
        Align2::LEFT_CENTER,
        &path,
        font,
        color(t.text),
        w,
    );
    let loc = if x.file.is_empty() {
        "no source location".to_owned()
    } else {
        format!("{}:{}", file_name(&x.file), x.line)
    };
    clipped_text(
        ui,
        pos2(rect.left() + 12.0, rect.top() + 28.0),
        Align2::LEFT_CENTER,
        &loc,
        FontId::proportional(11.0),
        dim(t),
        w,
    );
    let clicked = resp.clicked();
    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(row_label(x)).monospace());
        ui.label(
            RichText::new(if x.select {
                "click: go to this instance pin"
            } else {
                "click: open the module that contains it"
            })
            .color(dim(t))
            .size(11.5),
        );
    });
    clicked
}
