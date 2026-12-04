//! The signal panel of the selected wire, pin or port: the source lines using it (ADR-0011) and,
//! in a second tab, the endpoints of its trace. Stays open while the user follows it around the
//! hierarchy.

use egui::text::LayoutJob;
use egui::{
    Align, Align2, CornerRadius, FontId, Layout, RichText, Sense, Stroke, StrokeKind, TextFormat,
    Ui, pos2, vec2,
};
use rtlv_render::Theme;

use super::{App, Cmd, Out};
use crate::code::{CodeData, CodeEntry, FileState, Section};
use crate::pipeline::{RowRole, TraceRow, UNUSED_STUBS};
use crate::state::Action;
use crate::theme::color;
use crate::widgets::{Icon, chip, clipped_text, dim, elide, icon_button, row, strong};

const ROW_H: f32 = 38.0;
/// Short downstream lists start open.
const SHOWN_DOWNSTREAM: usize = 12;
/// Below this width drivers and loads stack instead of sitting side by side.
const TWO_COLUMNS: f32 = 600.0;
/// Entries of one section listed at most.
const LISTED: usize = 200;
/// With more uses than this, instances other than the first two start folded.
const OPEN_ENTRIES: usize = 150;

fn role_name(r: RowRole) -> &'static str {
    match r {
        RowRole::Driver => "driver",
        RowRole::Load => "load",
        RowRole::Unresolved => "unresolved",
    }
}

/// Accessible text of one code entry.
pub fn entry_label(s: Section, e: &CodeEntry) -> String {
    let stale = match e.snippet.state {
        FileState::Current => "",
        FileState::Changed => " (file changed since build)",
        FileState::Missing => " (file not found)",
    };
    format!(
        "code {}: {}:{}:{} {}{stale}: {}",
        s.title(),
        file_name(&e.file),
        e.line,
        e.col,
        e.what,
        e.snippet.text
    )
}

/// Accessible name of the button leading from a code entry to the canvas.
pub fn show_label(path: &str, e: &CodeEntry) -> String {
    format!(
        "show on canvas: {path} {}:{}:{} {}",
        file_name(&e.file),
        e.line,
        e.col,
        e.what
    )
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
                    let label = if k.bundle == UNUSED_STUBS {
                        format!("{verb} unused signals")
                    } else if k.bundle.starts_with("dense:") {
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
        let rows_tab = self.state.session.trace_rows;
        ui.horizontal(|ui| {
            // the endpoints of the signal itself, without what it feeds through logic
            let n = trace
                .result
                .as_ref()
                .map_or(0, |r| r.rows.iter().filter(|x| x.direct).count());
            for (tab, name) in [(false, "Code"), (true, "Drivers and loads")] {
                let r = ui.selectable_label(rows_tab == tab, name);
                if tab && n > 0 {
                    chip(ui, t, &n.to_string(), t.accent[3]);
                }
                if r.clicked() && rows_tab != tab {
                    out.actions.push(Action::SetTraceRows(tab));
                }
            }
            ui.add_space(8.0);
            if trace
                .result
                .as_ref()
                .is_some_and(|r| r.nets.len() > r.wired.len() && !r.wired.is_empty())
            {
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
                ui.add_space(8.0);
            }
            let help = if rows_tab {
                "Drivers set this signal, loads read it. Click a row to go there."
            } else {
                "Every use in the sources. Click a line to open it in the editor."
            };
            ui.add(egui::Label::new(RichText::new(help).size(12.0).color(dim(t))).truncate())
                .on_hover_text(format!(
                    "{help}\nThe canvas lights its wires. The panel stays until you close it \
                     (\u{00d7} or Esc)."
                ));
        });
        let Some(r) = &trace.result else { return };
        if r.signals.len() > 1 {
            egui::CollapsingHeader::new(format!("Signals in this wire ({})", r.signals.len()))
                .id_salt(("members", trace.id.0))
                .default_open(r.signals.len() <= 40)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("member_list")
                        .max_height(50.0)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for (i, (name, _)) in r.signals.iter().enumerate() {
                                    if ui
                                        .selectable_label(
                                            trace.member == i,
                                            RichText::new(elide(name, 48)).monospace().size(11.5),
                                        )
                                        .on_hover_text(format!("Show the code of {name}"))
                                        .clicked()
                                    {
                                        out.cmds.push(Cmd::Member(i));
                                    }
                                }
                            });
                        });
                });
        }
        let of = |role: Option<RowRole>, direct: bool| {
            r.rows
                .iter()
                .enumerate()
                .filter(move |(_, x)| x.direct == direct && role.is_none_or(|w| x.role == w))
        };
        if !rows_tab {
            match &r.code {
                Some(code) => code_list(ui, t, trace.id.0, code, r.member != trace.member, out),
                None => {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(if r.what == "bundled wire" {
                            "Which signals this wire carries cannot be told. Expand the bundle, \
                             or click one of its pins."
                        } else {
                            "No signal of the sources stands behind this item."
                        })
                        .color(dim(t)),
                    );
                }
            }
            return;
        }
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
                match trace_row(ui, t, x, trace.selected == Some(i)) {
                    Some(RowClick::Go) => out.trace_row = Some(i),
                    Some(RowClick::Open) => {
                        out.cmds
                            .push(Cmd::OpenSource(x.file.clone(), x.line, x.col));
                    }
                    None => {}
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

fn code_list(ui: &mut Ui, t: &Theme, id: u32, code: &CodeData, loading: bool, out: &mut Out) {
    if let Some(e) = &code.error {
        ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
        return;
    }
    if loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("loading…").size(12.0).color(dim(t)));
        });
    }
    if code
        .entries()
        .any(|e| e.snippet.state == FileState::Changed)
    {
        ui.label(
            RichText::new(
                "Files changed since build: the marked lines are read as they are now and may \
                 not be the ones meant.",
            )
            .size(12.0)
            .color(ui.visuals().warn_fg_color),
        );
    }
    let total = code.entries().count();
    if total == 0 {
        ui.label(RichText::new("No use of this signal is recorded.").color(dim(t)));
    }
    egui::ScrollArea::vertical()
        .id_salt(("code", id))
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut index = 0;
            for (g, group) in code.groups.iter().enumerate() {
                let n: usize = group.sections.iter().map(|s| s.1.len()).sum();
                let title = format!("{}  ·  {}  ({n})", group.path, group.def);
                let first = index;
                egui::CollapsingHeader::new(RichText::new(title).size(13.0).strong())
                    .id_salt(("code_group", &group.path))
                    .default_open(total <= OPEN_ENTRIES || g < 2)
                    .show(ui, |ui| {
                        let mut index = first;
                        let names = group.nets.join(", ");
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("here: {names}"))
                                    .size(11.5)
                                    .color(dim(t)),
                            )
                            .truncate(),
                        );
                        if !group.complete {
                            ui.label(
                                RichText::new(
                                    "This module was not completely analysed: uses may be \
                                     missing.",
                                )
                                .size(12.0)
                                .color(ui.visuals().warn_fg_color),
                            );
                        }
                        for (section, entries) in &group.sections {
                            let head = format!("{} ({})", section.title(), entries.len());
                            let rt = strong(ui, head, 12.0);
                            ui.label(rt);
                            for e in entries.iter().take(LISTED) {
                                match code_row(ui, t, *section, &group.path, e) {
                                    Some(RowClick::Go) => out.cmds.push(Cmd::CodeEntry(index)),
                                    Some(RowClick::Open) => out.cmds.push(Cmd::OpenSource(
                                        e.file.clone(),
                                        e.line,
                                        e.col,
                                    )),
                                    None => {}
                                }
                                index += 1;
                            }
                            let more = entries.len().saturating_sub(LISTED);
                            if more > 0 {
                                ui.label(
                                    RichText::new(format!("{more} more not listed"))
                                        .size(11.5)
                                        .color(dim(t)),
                                );
                                index += more;
                            }
                        }
                    });
                index += n;
            }
        });
}

/// Width of the button leading to the canvas.
const SHOW_W: f32 = 62.0;

/// One use: its source line with the use marked, and where it is. Clicking the line opens it.
fn code_row(ui: &mut Ui, t: &Theme, s: Section, path: &str, e: &CodeEntry) -> Option<RowClick> {
    let (rect, resp) = row(ui, t, ROW_H, false, entry_label(s, e));
    let at = egui::Rect::from_min_size(
        pos2(rect.right() - SHOW_W - 8.0, rect.center().y - 11.0),
        vec2(SHOW_W, 22.0),
    );
    let b = ui.interact(at, resp.id.with("show"), Sense::click());
    let name = show_label(path, e);
    b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone()));
    let clicked = if b.clicked() {
        Some(RowClick::Go)
    } else {
        resp.clicked().then_some(RowClick::Open)
    };
    if !ui.is_rect_visible(rect) {
        return clicked;
    }
    ui.painter().rect_stroke(
        at,
        CornerRadius::same(6),
        Stroke::new(1.0, color(if b.hovered() { t.select } else { t.border })),
        StrokeKind::Inside,
    );
    ui.painter().text(
        at.center(),
        Align2::CENTER_CENTER,
        "on canvas",
        FontId::proportional(11.0),
        color(t.text),
    );
    b.on_hover_text("Show this use on the canvas");
    let w = rect.width() - SHOW_W - 28.0;
    let left = rect.left() + 12.0;
    let stale = e.snippet.state != FileState::Current;
    let mut job = LayoutJob::default();
    let text = &e.snippet.text;
    let plain = TextFormat {
        font_id: FontId::monospace(11.5),
        color: if stale { dim(t) } else { color(t.text) },
        ..Default::default()
    };
    // in a changed file the columns mean something only if the name is still there
    let mark = e
        .snippet
        .highlight
        .filter(|_| !stale || e.snippet.marked().contains(&e.net));
    match mark {
        Some((a, z)) if z <= text.len() => {
            let marked = TextFormat {
                color: color(t.text),
                background: color(t.highlight).gamma_multiply(if stale { 0.14 } else { 0.34 }),
                underline: Stroke::new(1.0, color(t.highlight)),
                ..plain.clone()
            };
            job.append(&text[..a], 0.0, plain.clone());
            job.append(&text[a..z], 0.0, marked);
            job.append(&text[z..], 0.0, plain.clone());
        }
        _ if text.is_empty() => job.append("(line not available)", 0.0, plain.clone()),
        _ => job.append(text, 0.0, plain.clone()),
    }
    if e.snippet.more_lines > 0 {
        job.append("  \u{2026}", 0.0, plain);
    }
    let clip = egui::Rect::from_min_size(pos2(left, rect.top()), vec2(w, rect.height()));
    let galley = ui.fonts(|f| f.layout_job(job));
    let y = rect.top() + 12.0 - galley.size().y / 2.0;
    ui.painter_at(clip)
        .galley(pos2(left, y), galley, color(t.text));
    let bits = e
        .bits
        .as_ref()
        .map_or_else(String::new, |b| format!("  ·  {} {b}", e.net));
    let state = match e.snippet.state {
        FileState::Current => "",
        FileState::Changed => "file changed since build  ·  ",
        FileState::Missing => "file not found  ·  ",
    };
    let place = format!(
        "{state}{}:{}:{}  ·  {}{bits}",
        file_name(&e.file),
        e.line,
        e.col,
        e.what
    );
    clipped_text(
        ui,
        pos2(left, rect.top() + 28.0),
        Align2::LEFT_CENTER,
        &place,
        FontId::proportional(11.0),
        if stale {
            ui.visuals().warn_fg_color
        } else {
            dim(t)
        },
        w,
    );
    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(&e.snippet.text).monospace());
        ui.label(
            RichText::new(format!("{}:{}:{}", e.file, e.line, e.col))
                .color(dim(t))
                .size(11.5),
        );
        ui.label(
            RichText::new("click: open in editor")
                .color(dim(t))
                .size(11.5),
        );
    });
    clicked
}

/// Width of a row's "open in editor" button.
const OPEN_W: f32 = 44.0;

enum RowClick {
    /// Go to the endpoint.
    Go,
    /// Open its source location.
    Open,
}

fn trace_row(ui: &mut Ui, t: &Theme, x: &TraceRow, selected: bool) -> Option<RowClick> {
    let (rect, resp) = row(ui, t, ROW_H, selected, row_label(x));
    if selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.5, color(t.select)),
            StrokeKind::Inside,
        );
    }
    let openable = !x.file.is_empty();
    let w = rect.width() - 20.0 - if openable { OPEN_W + 6.0 } else { 0.0 };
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
    let mut click = resp.clicked().then_some(RowClick::Go);
    if openable {
        let at = egui::Rect::from_min_size(
            pos2(rect.right() - OPEN_W - 8.0, rect.center().y - 11.0),
            vec2(OPEN_W, 22.0),
        );
        let b = ui.interact(at, resp.id.with("open"), Sense::click());
        ui.painter().rect_stroke(
            at,
            CornerRadius::same(6),
            Stroke::new(1.0, color(if b.hovered() { t.select } else { t.border })),
            StrokeKind::Inside,
        );
        ui.painter().text(
            at.center(),
            Align2::CENTER_CENTER,
            "open",
            FontId::proportional(11.5),
            color(t.text),
        );
        let name = format!("open {}:{} in editor", x.file, x.line);
        b.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone()));
        if b.on_hover_text("Open in editor").clicked() {
            click = Some(RowClick::Open);
        }
    }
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
    click
}
