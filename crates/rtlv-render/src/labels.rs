//! Per-frame label placement: which text runs are visible with a given camera, where they land in
//! screen pixels and how opaque they are. The renderer draws exactly this list, so tests can check
//! legibility and non-overlap on the CPU.
//!
//! Rules: text fades in between [`LEGIBLE_LO`] and [`LEGIBLE_HI`] logical px per em.
//! `TextRun::keep` names (card titles, boundary ports) instead never drop below
//! [`LEGIBLE_HI`]: they are ellipsized into their box and vanish only when no text fits.
//! Zooming in over a card goes through three bands that never overprint: the far subtitle
//! leaves ([`OVERVIEW_FADE`]), the one title slides to the header ([`TITLE_MOVE`]), then the
//! close-up text arrives ([`DETAIL_FADE`]). Floating labels (`min_px > 0`) keep a minimum
//! screen size and are dropped when they would collide with a card or label.

use crate::camera::Camera;
use crate::lod::kind_weight;
use crate::scene::{Align, Far, RectInst, Scene, Show, TextRun, style};
use crate::text::{self, ASCENT_EM, DESCENT_EM};
use std::collections::HashMap;

/// Em size (logical px) below which text is hidden / from which it is fully opaque.
pub const LEGIBLE_LO: f32 = 6.2;
pub const LEGIBLE_HI: f32 = 7.4;
/// Logical zoom (logical px per world unit) bands of the overview / detail switch.
pub const OVERVIEW_FADE: [f32; 2] = [0.50, 0.53];
pub const TITLE_MOVE: [f32; 2] = [0.53, 0.58];
pub const DETAIL_FADE: [f32; 2] = [0.58, 0.64];
/// Pill padding around a label, in em: horizontal per side, and total pill height.
pub const PILL_PAD_EM: f32 = 0.65;
pub const PILL_H_EM: f32 = 1.65;

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// Index into `Scene::text_runs`.
    pub run: usize,
    pub layer: u32,
    /// Pixels per em on screen.
    pub px: f32,
    /// Left end of the baseline, screen pixels.
    pub origin: [f32; 2],
    /// Line box `[x, y, w, h]` in screen pixels.
    pub rect: [f32; 4],
    /// Pill behind the text, screen pixels.
    pub pill: Option<[f32; 4]>,
    pub alpha: f32,
    /// Depth fade toward the fog colour.
    pub fog: f32,
    /// Text drawn instead of the run's (a `keep` name shortened to the room it has).
    pub text: Option<String>,
}

impl Label {
    /// The area the label covers (pill if any).
    pub fn area(&self) -> [f32; 4] {
        self.pill.unwrap_or(self.rect)
    }
}

fn smooth(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Opacity of text with `em` logical pixels per em.
pub fn legibility(em: f32) -> f32 {
    smooth(LEGIBLE_LO, LEGIBLE_HI, em)
}

/// Opacity factor of a [`Show`] class at logical zoom `z`.
pub fn show_alpha(show: Show, z: f32) -> f32 {
    match show {
        Show::Always => 1.0,
        Show::Overview => 1.0 - smooth(OVERVIEW_FADE[0], OVERVIEW_FADE[1], z),
        Show::Detail => smooth(DETAIL_FADE[0], DETAIL_FADE[1], z),
    }
}

pub fn fog_amount(layer: f32, front: f32) -> f32 {
    ((front - layer - 1.0) * 0.3).clamp(0.0, 0.75)
}

pub fn overlaps(a: [f32; 4], b: [f32; 4], tol: f32) -> bool {
    a[0] + tol < b[0] + b[2]
        && b[0] + tol < a[0] + a[2]
        && a[1] + tol < b[1] + b[3]
        && b[1] + tol < a[1] + a[3]
}

const CELL: f32 = 160.0;

#[derive(Default)]
struct Occupancy {
    rects: Vec<[f32; 4]>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl Occupancy {
    fn cells(r: [f32; 4], view: [f32; 2]) -> impl Iterator<Item = (i32, i32)> {
        let lo = |v: f32, max: f32| (v.clamp(0.0, max) / CELL).floor() as i32;
        let (x0, x1) = (lo(r[0], view[0]), lo(r[0] + r[2], view[0]));
        let (y0, y1) = (lo(r[1], view[1]), lo(r[1] + r[3], view[1]));
        (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
    }
    fn add(&mut self, r: [f32; 4], view: [f32; 2]) {
        let i = self.rects.len() as u32;
        self.rects.push(r);
        for c in Self::cells(r, view) {
            self.cells.entry(c).or_default().push(i);
        }
    }
    fn hit(&self, r: [f32; 4], view: [f32; 2]) -> bool {
        Self::cells(r, view).any(|c| {
            self.cells
                .get(&c)
                .is_some_and(|v| v.iter().any(|&i| overlaps(r, self.rects[i as usize], 0.5)))
        })
    }
}

/// Placement of a `keep` run; `None` when its box cannot hold a line of text.
fn place_kept(t: &TextRun, cam: &Camera, alpha: f32) -> Option<Label> {
    let ppp = cam.pixels_per_point();
    let slide = t.far.map_or(1.0, |_| {
        smooth(TITLE_MOVE[0], TITLE_MOVE[1], cam.zoom / ppp)
    });
    let far = t.far.unwrap_or(Far {
        pos: t.pos,
        size: t.size,
    });
    let mix = |a: f32, b: f32| a + (b - a) * slide;
    let natural = mix(far.size, t.size) * cam.zoom;
    let floor = LEGIBLE_HI * ppp;
    let px = natural.max(floor);
    let boxed = t.clip[2] > 0.0;
    let clip = if boxed {
        to_screen(cam, t.clip)
    } else {
        [-1e9, -1e9, 2e9, 2e9]
    };
    let line = (ASCENT_EM + DESCENT_EM) * px;
    if line > clip[3] + 0.5 * ppp {
        return None;
    }
    let pad = (3.0 * ppp).min(clip[2] * 0.08);
    let inner = clip[2] - 2.0 * pad;
    let near_room = if t.max_w > 0.0 {
        t.max_w * cam.zoom
    } else {
        inner
    };
    // runs that are neither sliding nor enlarged were already fitted when the scene was built
    let room = match t.far {
        Some(_) => Some(mix(inner, near_room).min(inner)),
        None => (natural < floor).then_some(inner),
    };
    let fitted = room.map(|w| text::ellipsize(t.face, px, &t.text, w));
    let shown: &str = fitted.as_deref().unwrap_or(&t.text);
    if shown.chars().all(|c| c == text::ELLIPSIS) {
        return None;
    }
    let w = text::measure(t.face, px, shown);
    let near = cam.project(glam::Vec2::new(t.pos[0], t.pos[1]));
    let away = cam.project(glam::Vec2::new(far.pos[0], far.pos[1]));
    let near_left = match t.align {
        Align::Left => near.x,
        Align::Center => near.x - w * 0.5,
        Align::Right => near.x - w,
    };
    let mut x = mix(away.x - w * 0.5, near_left);
    if boxed {
        x = x.min(clip[0] + clip[2] - pad - w).max(clip[0] + pad);
    }
    let mut base = (mix(away.y, near.y) + text::cap_em(t.face) * px * 0.5).round();
    if boxed {
        base -= (base + DESCENT_EM * px - (clip[1] + clip[3])).max(0.0);
        base += (clip[1] - (base - ASCENT_EM * px)).max(0.0);
    }
    let text = match fitted {
        Some(f) if f != t.text => Some(f.into_owned()),
        _ => None,
    };
    Some(Label {
        run: 0,
        layer: t.layer,
        px,
        origin: [x, base],
        rect: [x, base - ASCENT_EM * px, w, line],
        pill: None,
        alpha,
        fog: 0.0,
        text,
    })
}

/// World rectangle of a scene (scene-local) in screen pixels. `cam` must be rebased to the scene.
pub fn to_screen(cam: &Camera, r: [f32; 4]) -> [f32; 4] {
    let a = cam.project(glam::Vec2::new(r[0], r[1]));
    [a.x, a.y, r[2] * cam.zoom, r[3] * cam.zoom]
}

/// Visible labels, ordered by layer. `cam` must have the viewport and origin of `scene`;
/// `params` is [`crate::frame::FrameParams::params`].
pub fn place(scene: &Scene, cam: &Camera, params: &[[f32; 4]]) -> Vec<Label> {
    place_runs(&scene.text_runs, &scene.rects, cam, params)
}

/// [`place`] for explicit instance arrays (blended scenes).
pub fn place_runs(
    runs: &[TextRun],
    rects: &[RectInst],
    cam: &Camera,
    params: &[[f32; 4]],
) -> Vec<Label> {
    let ppp = cam.pixels_per_point();
    let zl = cam.zoom / ppp;
    let view = [cam.viewport.x, cam.viewport.y];
    let screen = [0.0, 0.0, view[0], view[1]];
    let front = cam.front_layer();
    let mut out = Vec::new();
    let mut floating = Vec::new();
    for (i, t) in runs.iter().enumerate() {
        let p = params.get(t.owner as usize).copied().unwrap_or([0.0; 4]);
        if t.keep {
            let alpha = kind_weight(t.kind, p) * t.alpha;
            if alpha >= 0.02
                && let Some(l) = place_kept(t, cam, alpha)
                && overlaps(l.rect, screen, 0.0)
            {
                out.push(Label {
                    run: i,
                    fog: fog_amount(t.layer as f32, front),
                    ..l
                });
            }
            continue;
        }
        let mut alpha = kind_weight(t.kind, p) * t.alpha * show_alpha(t.show, zl);
        if alpha < 0.02 {
            continue;
        }
        let world_px = t.size * cam.zoom;
        let px = world_px.max(t.min_px * ppp);
        alpha *= legibility(px / ppp);
        if alpha < 0.02 {
            continue;
        }
        let w = text::measure(t.face, px, &t.text);
        let anchor = cam.project(glam::Vec2::new(t.pos[0], t.pos[1]));
        let x = match t.align {
            Align::Left => anchor.x,
            Align::Center => anchor.x - w * 0.5,
            Align::Right => anchor.x - w,
        };
        let base = (anchor.y + text::cap_em(t.face) * px * 0.5).round();
        let rect = [x, base - ASCENT_EM * px, w, (ASCENT_EM + DESCENT_EM) * px];
        let pill = t.pill.then(|| {
            [
                x - PILL_PAD_EM * px,
                (anchor.y - PILL_H_EM * px * 0.5).round(),
                w + 2.0 * PILL_PAD_EM * px,
                (PILL_H_EM * px).round(),
            ]
        });
        let l = Label {
            run: i,
            layer: t.layer,
            px,
            origin: [x, base],
            rect,
            pill,
            alpha,
            fog: fog_amount(t.layer as f32, front),
            text: None,
        };
        if !overlaps(l.area(), screen, 0.0) {
            continue;
        }
        if t.min_px > 0.0 {
            floating.push(l);
        } else {
            out.push(l);
        }
    }
    if !floating.is_empty() {
        let mut occ = Occupancy::default();
        for l in &out {
            occ.add(l.area(), view);
        }
        for r in rects {
            if !matches!(
                r.style,
                style::CARD | style::GHOST | style::TAG | style::DASHED | style::DOTTED
            ) {
                continue;
            }
            let p = params.get(r.owner as usize).copied().unwrap_or([0.0; 4]);
            if kind_weight(r.kind as u32, p) < 0.5 {
                continue;
            }
            let s = to_screen(cam, r.rect);
            if overlaps(s, screen, 0.0) {
                occ.add(s, view);
            }
        }
        for l in floating {
            if !occ.hit(l.area(), view) {
                occ.add(l.area(), view);
                out.push(l);
            }
        }
        out.sort_by_key(|l| (l.layer, l.run));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{self, FrameOptions};
    use crate::lod::kind;

    fn scene() -> Scene {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 1000.0, 600.0]);
        let root = s.add_module("root", Some(top), 1, [0.0, 0.0, 1000.0, 600.0]);
        s.add_module("c", Some(root), 2, [100.0, 100.0, 220.0, 120.0]);
        let base = TextRun {
            owner: root as u32,
            layer: 2,
            kind: kind::NAME_TEXT,
            size: 14.0,
            ..Default::default()
        };
        for (text, show, size) in [
            ("detail", Show::Detail, 14.0),
            ("far", Show::Overview, 30.0),
        ] {
            s.push_text(TextRun {
                text: text.into(),
                show,
                size,
                pos: [200.0, 150.0],
                ..base.clone()
            });
        }
        // two floating labels at the same spot: only one survives
        for text in ["APB \u{b7} 7", "AXI \u{b7} 9"] {
            s.push_text(TextRun {
                text: text.into(),
                pos: [500.0, 300.0],
                min_px: 9.5,
                pill: true,
                ..base.clone()
            });
        }
        s.finish();
        s
    }

    fn at(zoom: f32, ppp: f32) -> Vec<String> {
        let s = scene();
        let mut c = Camera::with_pixels_per_point(&s, [1000.0 * ppp, 600.0 * ppp], ppp);
        c.zoom = zoom * ppp;
        let fp = frame::compute(&s, &c, &FrameOptions::default());
        place(&s, &c, &fp.params)
            .iter()
            .map(|l| s.text_runs[l.run].text.clone())
            .collect()
    }

    #[test]
    fn overview_and_detail_never_coexist() {
        let mut z = 0.2;
        while z < 1.2 {
            let v = at(z, 1.0);
            assert!(
                !(v.contains(&"detail".to_string()) && v.contains(&"far".to_string())),
                "{z}"
            );
            z += 0.005;
        }
        assert!(at(0.4, 1.0).contains(&"far".to_string()));
        assert!(at(1.0, 1.0).contains(&"detail".to_string()));
    }

    #[test]
    fn colliding_floating_labels_are_dropped() {
        for z in [0.1, 0.5, 1.0, 3.0] {
            let n = at(z, 1.0).iter().filter(|t| t.contains('\u{b7}')).count();
            assert_eq!(n, 1, "zoom {z}");
        }
    }

    #[test]
    fn thresholds_are_in_logical_pixels() {
        for z in [0.1, 0.45, 0.6, 1.0, 2.5] {
            assert_eq!(at(z, 1.0), at(z, 2.0), "zoom {z}");
        }
        assert_eq!(legibility(LEGIBLE_LO), 0.0);
        assert_eq!(legibility(LEGIBLE_HI), 1.0);
    }
}
