//! Map the render `Theme` tokens (doc 05) onto egui visuals so panels and canvas share one palette.

use std::sync::Arc;

use egui::epaint::Shadow;
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Visuals,
};
use rtlv_render::Theme;
use rtlv_render::theme::Rgba;

pub fn render_theme(dark: bool) -> Theme {
    if dark { Theme::dark() } else { Theme::light() }
}

pub fn color(c: Rgba) -> Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    Color32::from_rgb(q(c[0]), q(c[1]), q(c[2]))
}

pub fn to_rgba(c: Color32) -> Rgba {
    [
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
        1.0,
    ]
}

pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        1.0,
    ]
}

/// egui visuals derived from the tokens of `t` (`t.light > 0.5` selects the light base).
/// Panels and windows are the card surface; text fields sink to the canvas background.
pub fn visuals_for(t: &Theme) -> Visuals {
    let light = t.light > 0.5;
    let mut v = if light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    let bg = color(t.bg);
    let surface = color(t.surface);
    let alt = color(t.surface_alt);
    let text = color(t.text);
    let border = Stroke::new(1.0, color(t.border));
    let hover_fill = color(mix(t.surface, t.hover, 0.16));
    let active_fill = color(mix(t.surface, t.select, 0.30));
    v.panel_fill = surface;
    v.window_fill = surface;
    v.extreme_bg_color = bg;
    v.faint_bg_color = alt;
    v.code_bg_color = bg;
    // no override colour: hint and weak text must stay dimmer than body text
    v.override_text_color = None;
    v.hyperlink_color = color(t.accent[0]);
    v.warn_fg_color = color(t.accent[if light { 4 } else { 3 }]);
    v.error_fg_color = color(t.accent[5]);
    v.window_stroke = border;
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    let depth = if light { 40 } else { 130 };
    v.window_shadow = Shadow {
        offset: [0, 14],
        blur: 38,
        spread: 0,
        color: Color32::from_black_alpha(depth),
    };
    v.popup_shadow = Shadow {
        offset: [0, 8],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(depth),
    };
    v.selection.bg_fill = color(mix(t.surface, t.select, 0.28));
    v.selection.stroke = Stroke::new(1.0, color(t.select));
    v.striped = false;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.fg_stroke = Stroke::new(1.2, text);
        // small enough that a check box does not read as a radio button
        w.corner_radius = CornerRadius::same(5);
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_fill = surface;
    v.widgets.noninteractive.weak_bg_fill = surface;
    v.widgets.noninteractive.bg_stroke = border;
    v.widgets.inactive.bg_fill = color(mix(t.surface_alt, t.border, 0.55));
    v.widgets.inactive.weak_bg_fill = alt;
    v.widgets.inactive.bg_stroke = border;
    v.widgets.hovered.bg_fill = hover_fill;
    v.widgets.hovered.weak_bg_fill = hover_fill;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, color(t.hover));
    v.widgets.active.bg_fill = active_fill;
    v.widgets.active.weak_bg_fill = active_fill;
    v.widgets.active.bg_stroke = Stroke::new(1.0, color(t.select));
    v.widgets.open.bg_fill = alt;
    v.widgets.open.weak_bg_fill = alt;
    v.widgets.open.bg_stroke = border;
    v
}

const SEMIBOLD: &str = "semibold";

/// Lato (text) and DejaVu Sans Mono (code), the faces of the canvas; egui's own fonts stay as
/// symbol fallbacks. Takes effect on the next frame.
pub fn install_fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    for (name, bytes) in [
        ("lato", &include_bytes!("../assets/Lato-Regular.ttf")[..]),
        (
            "lato-semibold",
            &include_bytes!("../assets/Lato-Semibold.ttf")[..],
        ),
        (
            "dejavu-mono",
            &include_bytes!("../assets/DejaVuSansMono.ttf")[..],
        ),
    ] {
        f.font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let fallbacks = f.families[&FontFamily::Proportional].clone();
    let family = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallbacks.iter().cloned());
        v
    };
    f.families.insert(FontFamily::Proportional, family("lato"));
    f.families
        .insert(FontFamily::Name(SEMIBOLD.into()), family("lato-semibold"));
    f.families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "dejavu-mono".into());
    ctx.set_fonts(f);
}

/// The semibold family once [`install_fonts`] has taken effect.
pub fn semibold(ctx: &egui::Context) -> FontFamily {
    let f = FontFamily::Name(SEMIBOLD.into());
    if ctx.fonts(|x| x.families().contains(&f)) {
        f
    } else {
        FontFamily::Proportional
    }
}

/// Fonts sizes, spacing and colours of all chrome, for both of egui's style slots.
pub fn apply_style(ctx: &egui::Context, t: &Theme) {
    let visuals = visuals_for(t);
    ctx.all_styles_mut(|s| {
        s.visuals = visuals.clone();
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Heading, FontId::proportional(18.0)),
            (TextStyle::Monospace, FontId::monospace(11.5)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(11.0, 5.0);
        s.spacing.interact_size = egui::vec2(40.0, 26.0);
        s.spacing.window_margin = egui::Margin::same(16);
        s.spacing.menu_margin = egui::Margin::same(8);
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.interaction.selectable_labels = false;
        s.animation_time = 0.14;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtlv_render::theme::contrast_ratio;

    fn check(dark: bool) {
        let t = render_theme(dark);
        let v = visuals_for(&t);
        let name = t.name;
        let c = |a: Color32, b: Color32| contrast_ratio(to_rgba(a), to_rgba(b));
        let text = v.widgets.noninteractive.fg_stroke.color;
        let dim = v.weak_text_color();
        for (what, bg) in [
            ("panel", v.panel_fill),
            ("window", v.window_fill),
            ("faint", v.faint_bg_color),
            ("selection", v.selection.bg_fill),
            ("inactive", v.widgets.inactive.weak_bg_fill),
            ("field", v.extreme_bg_color),
            ("hovered", v.widgets.hovered.weak_bg_fill),
            ("active", v.widgets.active.weak_bg_fill),
        ] {
            assert!(
                c(text, bg) >= 4.5,
                "{name}: text on {what} = {}",
                c(text, bg)
            );
        }
        for (what, bg) in [("panel", v.panel_fill), ("window", v.window_fill)] {
            assert!(
                c(dim, bg) >= 3.0,
                "{name}: weak text on {what} = {}",
                c(dim, bg)
            );
        }
        for (what, bg) in [
            ("surface", t.surface),
            ("card", t.surface_alt),
            ("bg", t.bg),
        ] {
            assert!(
                contrast_ratio(t.text_dim, bg) >= 4.5,
                "{name}: dim text on {what}"
            );
        }
        assert!(c(v.hyperlink_color, v.panel_fill) >= 3.0, "{name}: link");
        assert!(
            c(v.widgets.hovered.bg_stroke.color, v.panel_fill) >= 3.0,
            "{name}: hover stroke"
        );
        assert!(
            c(v.widgets.active.bg_stroke.color, v.panel_fill) >= 3.0,
            "{name}: select stroke"
        );
    }

    #[test]
    fn contrast_both_themes() {
        check(true);
        check(false);
    }

    #[test]
    fn parity_and_mapping() {
        let (d, l) = (visuals_for(&Theme::dark()), visuals_for(&Theme::light()));
        assert!(d.dark_mode && !l.dark_mode);
        assert_ne!(d.panel_fill, l.panel_fill);
        assert_eq!(d.panel_fill, color(Theme::dark().surface));
        assert_eq!(d.extreme_bg_color, color(Theme::dark().bg));
        assert_eq!(l.window_fill, color(Theme::light().surface));
        // luminance order: light background is brighter than dark
        let lum = |c: Color32| rtlv_render::theme::luminance(to_rgba(c));
        assert!(lum(l.panel_fill) > lum(d.panel_fill));
    }
}
