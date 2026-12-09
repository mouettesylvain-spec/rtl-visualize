//! Style tokens (doc 05 "Themes (v1)"): `dark()` / `light()`, WCAG contrast helpers,
//! and a cross-fade transition.

pub type Rgba = [f32; 4];

/// Testbench component kinds in the order of [`Theme::tb_kind`] (and of the badges).
pub const TB_KINDS: [&str; 10] = [
    "TEST", "ENV", "AGT", "DRV", "MON", "SQR", "SB", "SUB", "FIFO", "COMP",
];

/// Fraction of the kind colour in a kind badge's fill (`style::CHIP` with a kind token; the
/// shader uses the same mix).
pub fn badge_fill(t: &Theme, c: Rgba) -> Rgba {
    let k = 0.12 + 0.06 * t.light;
    std::array::from_fn(|i| t.surface[i] + (c[i] - t.surface[i]) * k)
}

/// sRGB hex (0xRRGGBB) to a straight-alpha sRGB colour. The renderer outputs sRGB values
/// directly to a non-sRGB surface, so blending happens in gamma space (predictable).
pub const fn hex(c: u32) -> Rgba {
    [
        ((c >> 16) & 0xff) as f32 / 255.0,
        ((c >> 8) & 0xff) as f32 / 255.0,
        (c & 0xff) as f32 / 255.0,
        1.0,
    ]
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    /// 0.0 = dark (glow), 1.0 = light (soft shadow). Fractional while cross-fading.
    pub light: f32,
    pub bg: Rgba,
    /// Card body.
    pub surface: Rgba,
    /// Card header band.
    pub surface_alt: Rgba,
    /// Hairline borders.
    pub border: Rgba,
    /// Fill of the focus-module container.
    pub frame: Rgba,
    /// Background dot grid.
    pub grid: Rgba,
    /// Drop-shadow colour; alpha is its strength.
    pub shadow: Rgba,
    pub text: Rgba,
    pub text_dim: Rgba,
    pub wire: Rgba,
    pub wire_dim: Rgba,
    pub accent: [Rgba; 8],
    pub bundle_accents: [Rgba; 4],
    /// Testbench component kinds (ADR-0013), indexed like [`TB_KINDS`]: card accent, badge
    /// text and swatch. AA (4.5:1) as text on the surface, the background and a badge.
    pub tb_kind: [Rgba; 10],
    pub select: Rgba,
    pub hover: Rgba,
    /// Glow colour of trace-result highlight sets (distinct from select and hover).
    pub highlight: Rgba,
    pub fog: Rgba,
}

impl Theme {
    pub fn dark() -> Self {
        let bg = hex(0x0d0f14);
        Self {
            name: "dark",
            light: 0.0,
            bg,
            surface: hex(0x181b23),
            surface_alt: hex(0x1f232e),
            border: hex(0x2f3543),
            frame: hex(0x11141b),
            grid: hex(0x2a303d),
            shadow: [0.0, 0.0, 0.0, 0.55],
            text: hex(0xeaecf2),
            text_dim: hex(0x9aa3b5),
            wire: hex(0x717d94),
            wire_dim: hex(0x636d81),
            accent: [
                hex(0x8196ff),
                hex(0x2dd4bf),
                hex(0x6ee7a0),
                hex(0xf5c451),
                hex(0xfb923c),
                hex(0xf87171),
                hex(0xc4a7ff),
                hex(0xf48fc4),
            ],
            bundle_accents: [hex(0xf9a03f), hex(0x4cc2ff), hex(0x4fdc9a), hex(0xb79bff)],
            tb_kind: [
                hex(0xc4a7ff),
                hex(0x8fa0ff),
                hex(0x2dd4bf),
                hex(0xfb923c),
                hex(0x4cc2ff),
                hex(0xf5c451),
                hex(0x6ee7a0),
                hex(0xf48fc4),
                hex(0xbef264),
                hex(0xb4bccc),
            ],
            select: hex(0x8b9cff),
            hover: hex(0xbcc6ff),
            highlight: hex(0xff4fd0),
            fog: bg,
        }
    }

    pub fn light() -> Self {
        let bg = hex(0xf4f5f8);
        Self {
            name: "light",
            light: 1.0,
            bg,
            surface: hex(0xffffff),
            surface_alt: hex(0xf8f9fc),
            border: hex(0xdde1e9),
            frame: hex(0xfbfbfd),
            grid: hex(0xccd2dd),
            shadow: [0.09, 0.12, 0.22, 0.16],
            text: hex(0x151823),
            text_dim: hex(0x545d6e),
            wire: hex(0x6a758b),
            wire_dim: hex(0x768093),
            accent: [
                hex(0x4a5bd4),
                hex(0x0f766e),
                hex(0x15803d),
                hex(0x92610a),
                hex(0xb94a08),
                hex(0xc42b35),
                hex(0x7c3aed),
                hex(0xbb2d79),
            ],
            bundle_accents: [hex(0xc25e08), hex(0x0477b8), hex(0x118a55), hex(0x7449d6)],
            tb_kind: [
                hex(0x6d28d9),
                hex(0x3f4fc4),
                hex(0x0d6b63),
                hex(0xa5420a),
                hex(0x0b5f8f),
                hex(0x7f5408),
                hex(0x13703a),
                hex(0xa82869),
                hex(0x47700d),
                hex(0x4f5767),
            ],
            select: hex(0x4f46e5),
            hover: hex(0x6a6ee8),
            highlight: hex(0xc4127f),
            fog: bg,
        }
    }

    /// Colour of the "new" marker (the green accent; the marker also differs in shape and text).
    pub fn new_marker(&self) -> Rgba {
        self.accent[2]
    }

    /// Colour of the warning marker of an unconnected item (the amber accent; the marker
    /// also differs in shape).
    pub fn warn_marker(&self) -> Rgba {
        self.accent[3]
    }

    /// Colour of the marker of an unused item.
    pub fn dim_marker(&self) -> Rgba {
        self.text_dim
    }

    /// Component-wise interpolation of every token.
    pub fn lerp(a: &Theme, b: &Theme, t: f32) -> Theme {
        let t = t.clamp(0.0, 1.0);
        let l = |x: Rgba, y: Rgba| -> Rgba { std::array::from_fn(|i| x[i] + (y[i] - x[i]) * t) };
        Theme {
            name: if t < 0.5 { a.name } else { b.name },
            light: a.light + (b.light - a.light) * t,
            bg: l(a.bg, b.bg),
            surface: l(a.surface, b.surface),
            surface_alt: l(a.surface_alt, b.surface_alt),
            border: l(a.border, b.border),
            frame: l(a.frame, b.frame),
            grid: l(a.grid, b.grid),
            shadow: l(a.shadow, b.shadow),
            text: l(a.text, b.text),
            text_dim: l(a.text_dim, b.text_dim),
            wire: l(a.wire, b.wire),
            wire_dim: l(a.wire_dim, b.wire_dim),
            accent: std::array::from_fn(|i| l(a.accent[i], b.accent[i])),
            bundle_accents: std::array::from_fn(|i| l(a.bundle_accents[i], b.bundle_accents[i])),
            tb_kind: std::array::from_fn(|i| l(a.tb_kind[i], b.tb_kind[i])),
            select: l(a.select, b.select),
            hover: l(a.hover, b.hover),
            highlight: l(a.highlight, b.highlight),
            fog: l(a.fog, b.fog),
        }
    }
}

fn lin(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance of an sRGB colour.
pub fn luminance(c: Rgba) -> f32 {
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio (1..21).
pub fn contrast_ratio(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Cross-fade between themes. `toggle()` starts a fade to the other built-in theme.
#[derive(Clone, Debug)]
pub struct ThemeTransition {
    from: Theme,
    to: Theme,
    t: f32,
}

impl ThemeTransition {
    /// Fade duration in seconds (doc requirement: <= 150 ms).
    pub const DURATION: f32 = 0.14;

    pub fn new(theme: Theme) -> Self {
        Self {
            from: theme.clone(),
            to: theme,
            t: 1.0,
        }
    }

    pub fn target(&self) -> &Theme {
        &self.to
    }

    pub fn is_animating(&self) -> bool {
        self.t < 1.0
    }

    pub fn set(&mut self, theme: Theme) {
        self.from = self.current();
        self.to = theme;
        self.t = 0.0;
    }

    pub fn toggle(&mut self) {
        let next = if self.to.light < 0.5 {
            Theme::light()
        } else {
            Theme::dark()
        };
        self.set(next);
    }

    pub fn update(&mut self, dt: f32) {
        if self.t < 1.0 {
            self.t = (self.t + dt / Self::DURATION).min(1.0);
        }
    }

    pub fn current(&self) -> Theme {
        if self.t >= 1.0 {
            return self.to.clone();
        }
        let e = self.t * self.t * (3.0 - 2.0 * self.t);
        Theme::lerp(&self.from, &self.to, e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(t: &Theme) {
        assert!(contrast_ratio(t.text, t.bg) >= 4.5, "{} text/bg", t.name);
        assert!(
            contrast_ratio(t.text_dim, t.bg) >= 4.5,
            "{} text_dim/bg",
            t.name
        );
        assert!(
            contrast_ratio(t.text, t.surface) >= 4.5,
            "{} text/surface",
            t.name
        );
        assert!(
            contrast_ratio(t.text_dim, t.surface) >= 4.5,
            "{} text_dim/surface",
            t.name
        );
        // WCAG AA for non-text graphical objects is 3:1.
        assert!(contrast_ratio(t.wire, t.bg) >= 3.0, "{} wire/bg", t.name);
        assert!(
            contrast_ratio(t.wire_dim, t.bg) >= 3.0,
            "{} wire_dim/bg",
            t.name
        );
        for c in [t.surface_alt, t.frame] {
            assert!(contrast_ratio(t.text_dim, c) >= 4.5, "{} text_dim", t.name);
        }
        for (i, a) in t.bundle_accents.iter().enumerate() {
            assert!(
                contrast_ratio(*a, t.surface) >= 3.0,
                "{} bundle[{i}]",
                t.name
            );
        }
        for (i, a) in t.accent.iter().enumerate() {
            assert!(contrast_ratio(*a, t.bg) >= 3.0, "{} accent[{i}]/bg", t.name);
        }
        for (i, a) in t.bundle_accents.iter().enumerate() {
            assert!(contrast_ratio(*a, t.bg) >= 3.0, "{} bundle[{i}]/bg", t.name);
        }
        assert!(
            contrast_ratio(t.select, t.bg) >= 3.0,
            "{} select/bg",
            t.name
        );
        assert!(contrast_ratio(t.hover, t.bg) >= 3.0, "{} hover/bg", t.name);
        assert!(
            contrast_ratio(t.highlight, t.bg) >= 3.0,
            "{} highlight/bg",
            t.name
        );
        assert!(contrast_ratio(t.highlight, t.select) >= 1.0);
        assert_ne!(t.highlight, t.select);
        assert_ne!(t.highlight, t.hover);
        // unconnected markers: graphical objects on cards, tags and the frame
        for c in [t.warn_marker(), t.dim_marker()] {
            for under in [t.bg, t.surface, t.frame] {
                assert!(contrast_ratio(c, under) >= 3.0, "{} markers", t.name);
            }
        }
        // the "!" of the warning marker is cut out in the surface colour
        assert!(contrast_ratio(t.warn_marker(), t.surface) >= 3.0);
        // testbench kinds: badge text on its tinted chip, name-sized text on cards and frame
        for (i, c) in t.tb_kind.iter().enumerate() {
            let k = TB_KINDS[i];
            for under in [t.bg, t.surface, t.surface_alt, t.frame, badge_fill(t, *c)] {
                assert!(contrast_ratio(*c, under) >= 4.5, "{} tb_kind {k}", t.name);
            }
        }
        // "new" marker: outline against bg, tag text (bg colour) on it
        assert!(
            contrast_ratio(t.new_marker(), t.bg) >= 4.5,
            "{} new/bg",
            t.name
        );
    }

    #[test]
    fn dark_is_wcag_aa() {
        check(&Theme::dark());
    }

    #[test]
    fn light_is_wcag_aa() {
        check(&Theme::light());
    }

    #[test]
    fn contrast_known_values() {
        let w = [1.0, 1.0, 1.0, 1.0];
        let b = [0.0, 0.0, 0.0, 1.0];
        assert!((contrast_ratio(w, b) - 21.0).abs() < 1e-3);
        assert!((contrast_ratio(w, w) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn lerp_endpoints() {
        let (d, l) = (Theme::dark(), Theme::light());
        assert_eq!(Theme::lerp(&d, &l, 0.0).bg, d.bg);
        assert_eq!(Theme::lerp(&d, &l, 1.0).bg, l.bg);
        let m = Theme::lerp(&d, &l, 0.5);
        assert!((m.light - 0.5).abs() < 1e-6);
    }

    #[test]
    fn transition_finishes_within_150ms() {
        const { assert!(ThemeTransition::DURATION <= 0.15) };
        let mut t = ThemeTransition::new(Theme::dark());
        t.toggle();
        assert!(t.is_animating());
        let mut elapsed = 0.0;
        while t.is_animating() {
            t.update(1.0 / 240.0);
            elapsed += 1.0 / 240.0;
            assert!(elapsed < 0.2);
        }
        assert!(elapsed <= 0.15 + 1.0 / 240.0);
        assert_eq!(t.current(), Theme::light());
        t.toggle();
        t.update(1.0);
        assert_eq!(t.current(), Theme::dark());
    }

    #[test]
    fn mid_fade_is_between() {
        let mut t = ThemeTransition::new(Theme::dark());
        t.toggle();
        t.update(ThemeTransition::DURATION * 0.5);
        let c = t.current();
        assert!(c.bg[0] > Theme::dark().bg[0] && c.bg[0] < Theme::light().bg[0]);
    }
}
