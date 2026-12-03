//! Small painted widgets shared by the chrome: cards, chips, icon buttons and list rows. All of
//! them take their colours from the canvas theme tokens and expose an accessible label.

use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};
use rtlv_render::Theme;

use crate::theme::{color, mix, semibold};

pub fn dim(t: &Theme) -> Color32 {
    color(t.text_dim)
}

/// `colour` at `strength` over the panel surface.
pub fn tint(t: &Theme, c: [f32; 4], strength: f32) -> Color32 {
    color(mix(t.surface, c, strength))
}

pub fn strong(ui: &Ui, text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).family(semibold(ui.ctx())).size(size)
}

/// Small upper-case caption above a group.
pub fn caption(ui: &mut Ui, t: &Theme, text: &str) {
    let rt = strong(ui, text.to_uppercase(), 10.5)
        .color(dim(t))
        .extra_letter_spacing(0.9);
    ui.label(rt);
}

/// A bordered, rounded group filling the available width.
pub fn card<R>(ui: &mut Ui, t: &Theme, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(color(t.surface_alt))
        .stroke(Stroke::new(1.0, color(t.border)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A card with a title row.
pub fn section<R>(ui: &mut Ui, t: &Theme, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    card(ui, t, |ui| {
        let rt = strong(ui, title, 13.5);
        ui.label(rt);
        ui.add_space(2.0);
        add(ui)
    })
}

/// A coloured pill.
pub fn chip(ui: &mut Ui, t: &Theme, text: &str, accent: [f32; 4]) -> Response {
    egui::Frame::new()
        .fill(tint(t, accent, 0.16))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).size(11.0).color(color(accent)))
                    .wrap_mode(egui::TextWrapMode::Extend),
            )
        })
        .inner
}

/// The one emphasised action of a group.
pub fn primary_button(ui: &mut Ui, t: &Theme, text: &str, enabled: bool) -> Response {
    let fill = color(mix(t.select, [0.0, 0.0, 0.0, 1.0], 0.28 * (1.0 - t.light)));
    let rt = RichText::new(text)
        .family(semibold(ui.ctx()))
        .color(Color32::WHITE);
    ui.add_enabled(
        enabled,
        egui::Button::new(rt).fill(fill).stroke(Stroke::NONE),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    ChevronRight,
    ChevronDown,
    Plus,
    Minus,
    Fit,
    Up,
    Fullscreen,
    Close,
    Search,
    Maximize,
    Restore,
}

/// Paint `icon` centred in `r` (14 px glyph box).
pub fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, c: Color32) {
    let m = r.center();
    let s = Stroke::new(1.6, c);
    let at = |x: f32, y: f32| pos2(m.x + x, m.y + y);
    let line = |pts: &[Pos2]| {
        p.add(egui::Shape::line(pts.to_vec(), s));
    };
    match icon {
        Icon::ChevronRight => line(&[at(-2.0, -4.0), at(2.5, 0.0), at(-2.0, 4.0)]),
        Icon::ChevronDown => line(&[at(-4.0, -2.0), at(0.0, 2.5), at(4.0, -2.0)]),
        Icon::Plus => {
            line(&[at(-5.0, 0.0), at(5.0, 0.0)]);
            line(&[at(0.0, -5.0), at(0.0, 5.0)]);
        }
        Icon::Minus => line(&[at(-5.0, 0.0), at(5.0, 0.0)]),
        Icon::Fit | Icon::Fullscreen => {
            let (o, i) = (6.0, 2.5);
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                if icon == Icon::Fit {
                    line(&[at(x * o, y * i), at(x * o, y * o), at(x * i, y * o)]);
                } else {
                    line(&[at(x * i, y * i), at(x * o, y * o)]);
                    line(&[
                        at(x * (o - 3.5), y * o),
                        at(x * o, y * o),
                        at(x * o, y * (o - 3.5)),
                    ]);
                }
            }
            if icon == Icon::Fit {
                p.circle_filled(m, 1.8, c);
            }
        }
        Icon::Up => {
            line(&[at(-4.5, -1.0), at(0.0, -5.5), at(4.5, -1.0)]);
            line(&[at(0.0, -5.0), at(0.0, 5.5)]);
        }
        Icon::Close => {
            line(&[at(-4.0, -4.0), at(4.0, 4.0)]);
            line(&[at(4.0, -4.0), at(-4.0, 4.0)]);
        }
        Icon::Maximize => {
            let q = Rect::from_center_size(m, vec2(10.0, 10.0));
            p.rect_stroke(q, CornerRadius::same(2), s, StrokeKind::Inside);
        }
        Icon::Restore => {
            let q = Rect::from_center_size(at(-1.5, 1.5), vec2(8.0, 8.0));
            p.rect_stroke(q, CornerRadius::same(2), s, StrokeKind::Inside);
            line(&[at(-2.0, -5.0), at(5.0, -5.0), at(5.0, 2.0)]);
        }
        Icon::Search => {
            p.circle_stroke(at(-1.2, -1.2), 4.2, s);
            line(&[at(2.0, 2.0), at(5.2, 5.2)]);
        }
    }
}

fn labelled(r: &Response, enabled: bool, label: &str) {
    let label = label.to_owned();
    r.widget_info(move || WidgetInfo::labeled(WidgetType::Button, enabled, label.clone()));
}

/// Square borderless button with a painted icon; `label` names it for tooltips and a11y.
pub fn icon_button(
    ui: &mut Ui,
    t: &Theme,
    icon: Icon,
    label: &str,
    size: f32,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), sense);
    let hot = ui
        .ctx()
        .animate_bool(r.id.with("hot"), enabled && r.hovered());
    if hot > 0.0 {
        let fill = tint(t, t.hover, 0.18).gamma_multiply(hot);
        ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    }
    let c = if enabled {
        color(t.text)
    } else {
        dim(t).gamma_multiply(0.45)
    };
    paint_icon(ui.painter(), rect, icon, c);
    labelled(&r, enabled, label);
    r.on_hover_text(label)
}

/// A full-width clickable row of height `h` with animated hover and a selection marker. The
/// caller paints the content into the returned rect.
pub fn row(ui: &mut Ui, t: &Theme, h: f32, selected: bool, label: String) -> (Rect, Response) {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let hot = ui.ctx().animate_bool(r.id.with("hot"), r.hovered());
    let on = ui.ctx().animate_bool(r.id.with("sel"), selected);
    let radius = CornerRadius::same(7);
    if hot > 0.0 {
        ui.painter()
            .rect_filled(rect, radius, tint(t, t.hover, 0.11).gamma_multiply(hot));
    }
    if on > 0.0 {
        ui.painter()
            .rect_filled(rect, radius, tint(t, t.select, 0.24).gamma_multiply(on));
        let bar = Rect::from_min_size(
            pos2(rect.left() + 1.0, rect.top() + 5.0),
            vec2(3.0, rect.height() - 10.0),
        );
        ui.painter().rect_filled(
            bar,
            CornerRadius::same(2),
            color(t.select).gamma_multiply(on),
        );
    }
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, color(t.select)),
            StrokeKind::Inside,
        );
    }
    r.widget_info(move || {
        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, label.clone())
    });
    (rect, r)
}

/// A type or parameter text without the structural hashes (`#` and 16 hex digits) that tell
/// equally named types apart. For display only: copying keeps the full text.
pub fn strip_type_hashes(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('#') {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('#') {
        let tail = &rest.as_bytes()[i + 1..];
        let hash = tail.len() >= 16
            && tail[..16].iter().all(u8::is_ascii_hexdigit)
            && !tail.get(16).is_some_and(u8::is_ascii_alphanumeric);
        out.push_str(&rest[..i]);
        if hash {
            rest = &rest[i + 17..];
        } else {
            out.push('#');
            rest = &rest[i + 1..];
        }
    }
    out.push_str(rest);
    out.into()
}

/// `s` with its middle replaced by an ellipsis when longer than `max` characters. The end (the
/// most telling part of a path or a name) gets the larger share.
pub fn elide(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_owned();
    }
    let head = max.saturating_sub(1) * 2 / 5;
    let tail = max.saturating_sub(1) - head;
    let mut o: String = s.chars().take(head).collect();
    o.push('\u{2026}');
    o.extend(s.chars().skip(n - tail));
    o
}

/// A floating card over the canvas, placed with its `pivot` corner at `pos`.
pub fn floating(
    ctx: &egui::Context,
    t: &Theme,
    id: &str,
    pos: Pos2,
    pivot: Align2,
    add: impl FnOnce(&mut Ui),
) {
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Middle)
        .fixed_pos(pos)
        .pivot(pivot)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(color(t.surface))
                .stroke(Stroke::new(1.0, color(t.border)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(12, 8))
                .shadow(ui.visuals().popup_shadow)
                .show(ui, add);
        });
}

/// Text that is only ever shown shortened (`short`), with buttons to unfold the whole of it in
/// a bounded, wrapping box and to copy it. `what` names the buttons.
pub struct LongText<'a> {
    pub what: &'a str,
    pub full: &'a str,
    pub open: bool,
}

#[derive(Default)]
pub struct LongClicks {
    pub toggle: bool,
    pub copy: bool,
}

impl LongText<'_> {
    /// The "Expand" and (with `copy`) "Copy" buttons; place them next to the short form.
    pub fn buttons(&self, ui: &mut Ui, copy: bool) -> LongClicks {
        let mut c = LongClicks::default();
        let verb = if self.open { "Collapse" } else { "Expand" };
        for (text, label, hit) in [
            (
                verb,
                format!("{} {}", verb.to_lowercase(), self.what),
                &mut c.toggle,
            ),
            ("Copy", format!("copy {}", self.what), &mut c.copy),
        ]
        .into_iter()
        .take(if copy { 2 } else { 1 })
        {
            let r = ui.add(egui::Button::new(RichText::new(text).size(11.0)).small());
            r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label.clone()));
            *hit = r.clicked();
        }
        c
    }

    /// The unfolded text, wrapped anywhere, scrolling after a few lines.
    pub fn body(&self, ui: &mut Ui, t: &Theme) {
        if !self.open {
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt(("long", self.what))
            .max_height(140.0)
            .show(ui, |ui| {
                let mut job = egui::text::LayoutJob::simple(
                    self.full.to_owned(),
                    FontId::monospace(11.0),
                    color(t.text),
                    ui.available_width(),
                );
                job.wrap.break_anywhere = true;
                ui.add(egui::Label::new(job));
            });
    }
}

/// One line of text ending in an ellipsis when wider than `max_w`; returns the painted width.
pub fn clipped_text(
    ui: &Ui,
    pos: Pos2,
    anchor: Align2,
    text: &str,
    font: FontId,
    c: Color32,
    max_w: f32,
) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, c);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(0.0));
    let g = ui.fonts(|f| f.layout_job(job));
    let size = g.size();
    let r = anchor.anchor_size(pos, size);
    ui.painter().galley(r.min, g, c);
    size.x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_hashes_are_hidden_and_only_them() {
        assert_eq!(
            strip_type_hashes("struct{logic a;}t#0123456789abcdef"),
            "struct{logic a;}t"
        );
        assert_eq!(
            strip_type_hashes("a#00000000deadBEEF b#00000000deadbeef;"),
            "a b;"
        );
        for keep in ["#(4)", "x#123", "x#0123456789abcdef0", "é#zz", "#"] {
            assert_eq!(strip_type_hashes(keep), keep);
        }
    }

    #[test]
    fn elide_keeps_head_and_tail() {
        assert_eq!(elide("short", 10), "short");
        let e = elide("top.u_a.u_b.u_c.u_leaf", 12);
        assert_eq!(e.chars().count(), 12);
        assert!(e.starts_with("top.") && e.ends_with("u_leaf"), "{e}");
    }
}
