//! Fonts, metrics, fitting and the glyph cache.
//!
//! Fonts: Lato Regular / Semibold (SIL OFL 1.1, `assets/Lato-LICENSE.txt`) for UI text and
//! DejaVu Sans Mono (Bitstream Vera licence, `assets/DejaVuSansMono-LICENSE.txt`) for widths.
//!
//! Glyphs are rasterised on demand at the exact on-screen pixel size (analytic coverage from
//! `ab_glyph`, four horizontal sub-pixel positions for small sizes, baseline snapped to a pixel
//! row), so text is as sharp at 8 px as at 300 px and at any pixels-per-point. Metrics are
//! unhinted and therefore linear: a label that fits its box in world units fits at every zoom.

use ab_glyph::{Font as _, FontRef, PxScale, point};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Face {
    #[default]
    Regular,
    Semibold,
    Mono,
}

impl Face {
    pub const ALL: [Face; 3] = [Face::Regular, Face::Semibold, Face::Mono];
}

/// Extent above / below the baseline (in em) of the line box used for fitting and overlap tests.
pub const ASCENT_EM: f32 = 0.78;
pub const DESCENT_EM: f32 = 0.22;
pub const ELLIPSIS: char = '\u{2026}';

/// Largest rasterisation size (pixels per em); bigger text is scaled from this.
const MAX_RASTER_PX: f32 = 400.0;
pub const ATLAS_SIZE: u32 = 2048;
const PAD: u32 = 1;

struct FontData {
    font: FontRef<'static>,
    units_per_em: f32,
    /// Advance in em of the printable ASCII range.
    ascii: [f32; 95],
    cap_em: f32,
}

fn load(bytes: &'static [u8]) -> FontData {
    let font = FontRef::try_from_slice(bytes).expect("bundled font parses");
    let upem = font.units_per_em().unwrap_or(1000.0);
    let mut ascii = [0.0f32; 95];
    for (i, a) in ascii.iter_mut().enumerate() {
        let ch = char::from_u32(32 + i as u32).unwrap_or(' ');
        *a = font.h_advance_unscaled(font.glyph_id(ch)) / upem;
    }
    let cap = font
        .outline(font.glyph_id('H'))
        .map_or(0.72, |o| (o.bounds.max.y - o.bounds.min.y).abs() / upem);
    FontData {
        font,
        units_per_em: upem,
        ascii,
        cap_em: cap,
    }
}

fn data(face: Face) -> &'static FontData {
    static FONTS: OnceLock<[FontData; 3]> = OnceLock::new();
    &FONTS.get_or_init(|| {
        [
            load(include_bytes!("../assets/Lato-Regular.ttf")),
            load(include_bytes!("../assets/Lato-Semibold.ttf")),
            load(include_bytes!("../assets/DejaVuSansMono.ttf")),
        ]
    })[face as usize]
}

/// Character actually drawn for `ch` (unknown glyphs become `?`).
fn resolve(face: Face, ch: char) -> char {
    if (' '..='~').contains(&ch) || data(face).font.glyph_id(ch).0 != 0 {
        ch
    } else {
        '?'
    }
}

/// Pen advance of `ch` in em.
pub fn advance_em(face: Face, ch: char) -> f32 {
    let d = data(face);
    let ch = resolve(face, ch);
    match (ch as u32).checked_sub(32) {
        Some(i) if i < 95 => d.ascii[i as usize],
        _ => d.font.h_advance_unscaled(d.font.glyph_id(ch)) / d.units_per_em,
    }
}

/// Cap height in em.
pub fn cap_em(face: Face) -> f32 {
    data(face).cap_em
}

/// Width of `text` at em size `size` (any unit).
pub fn measure(face: Face, size: f32, text: &str) -> f32 {
    text.chars().map(|c| advance_em(face, c)).sum::<f32>() * size
}

/// `text` if it fits in `max_w`, else its longest prefix plus an ellipsis; empty if not even the
/// ellipsis fits.
pub fn ellipsize(face: Face, size: f32, text: &str, max_w: f32) -> Cow<'_, str> {
    let slack = max_w + size * 1e-3;
    if measure(face, size, text) <= slack {
        return Cow::Borrowed(text);
    }
    let dots = advance_em(face, ELLIPSIS) * size;
    if dots > slack {
        return Cow::Borrowed("");
    }
    let mut w = dots;
    let mut out = String::new();
    for ch in text.chars() {
        w += advance_em(face, ch) * size;
        if w > slack {
            break;
        }
        out.push(ch);
    }
    while out.ends_with([' ', '_', '.']) {
        out.pop();
    }
    out.push(ELLIPSIS);
    Cow::Owned(out)
}

/// A rasterised glyph in the atlas. `offset` is the top-left of the bitmap relative to the
/// (integer) pen position on the baseline, in pixels of the rasterised size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slot {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub offset: [f32; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    face: Face,
    ch: char,
    size: u32,
    bin: u8,
}

/// Bitmap waiting to be copied into the GPU atlas.
pub struct Upload {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

/// Size-exact glyph cache with a shelf allocator over a square R8 atlas.
pub struct GlyphCache {
    size: u32,
    map: HashMap<Key, Option<Slot>>,
    /// (y, height, next free x)
    shelves: Vec<(u32, u32, u32)>,
    next_y: u32,
    uploads: Vec<Upload>,
}

/// One glyph quad in screen pixels with its atlas rectangle in texels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
}

/// Rasterisation size used for an on-screen size of `px` (pixels per em).
pub fn raster_px(px: f32) -> f32 {
    let px = px.clamp(1.0, MAX_RASTER_PX);
    if px < 64.0 {
        (px * 8.0).round() / 8.0
    } else {
        px.round()
    }
}

impl Default for GlyphCache {
    fn default() -> Self {
        Self::new(ATLAS_SIZE)
    }
}

impl GlyphCache {
    pub fn new(size: u32) -> GlyphCache {
        GlyphCache {
            size,
            map: HashMap::new(),
            shelves: Vec::new(),
            next_y: 0,
            uploads: Vec::new(),
        }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.shelves.clear();
        self.next_y = 0;
        self.uploads.clear();
    }

    pub fn take_uploads(&mut self) -> Vec<Upload> {
        std::mem::take(&mut self.uploads)
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w > self.size || h > self.size {
            return None;
        }
        let mut best: Option<usize> = None;
        for (i, &(_, sh, sx)) in self.shelves.iter().enumerate() {
            if sh >= h
                && sh <= h + h / 4 + 2
                && sx + w <= self.size
                && best.is_none_or(|b| self.shelves[b].1 > sh)
            {
                best = Some(i);
            }
        }
        if best.is_none() {
            if self.next_y + h > self.size {
                return None;
            }
            self.shelves.push((self.next_y, h, 0));
            self.next_y += h;
            best = Some(self.shelves.len() - 1);
        }
        let s = &mut self.shelves[best?];
        let at = (s.2, s.0);
        s.2 += w;
        Some(at)
    }

    /// `Ok(None)` = nothing to draw (space); `Err(())` = the atlas is full.
    fn slot(&mut self, face: Face, ch: char, px: f32, bin: u8) -> Result<Option<Slot>, ()> {
        let key = Key {
            face,
            ch,
            size: px.to_bits(),
            bin,
        };
        if let Some(s) = self.map.get(&key) {
            return Ok(*s);
        }
        let d = data(face);
        let scale = PxScale::from(px * d.font.height_unscaled() / d.units_per_em);
        let glyph = d
            .font
            .glyph_id(resolve(face, ch))
            .with_scale_and_position(scale, point(bin as f32 * 0.25, 0.0));
        let slot = match d.font.outline_glyph(glyph) {
            None => None,
            Some(o) => {
                let b = o.px_bounds();
                let (gw, gh) = (b.width().ceil() as u32, b.height().ceil() as u32);
                let (w, h) = (gw + 2 * PAD, gh + 2 * PAD);
                let (x, y) = self.alloc(w, h).ok_or(())?;
                let mut pixels = vec![0u8; (w * h) as usize];
                o.draw(|gx, gy, c| {
                    if gx < gw && gy < gh {
                        pixels[((gy + PAD) * w + gx + PAD) as usize] =
                            (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                });
                self.uploads.push(Upload { x, y, w, h, pixels });
                Some(Slot {
                    x,
                    y,
                    w,
                    h,
                    offset: [b.min.x - PAD as f32, b.min.y - PAD as f32],
                })
            }
        };
        self.map.insert(key, slot);
        Ok(slot)
    }

    /// Appends the glyph quads of `text` drawn with its baseline starting at `origin` (screen
    /// pixels) at `px` pixels per em. Glyphs outside `viewport` are skipped (not rasterised).
    /// Returns `false` when the atlas ran out of space (clear it and lay out the frame again).
    pub fn layout(
        &mut self,
        face: Face,
        text: &str,
        px: f32,
        origin: [f32; 2],
        viewport: [f32; 2],
        out: &mut Vec<Quad>,
    ) -> bool {
        let rpx = raster_px(px);
        let scale = px / rpx;
        let base = origin[1].round();
        let sub = px < 48.0;
        let mut pen = origin[0];
        let inv = 1.0 / self.size as f32;
        for ch in text.chars() {
            let adv = advance_em(face, ch) * px;
            let at = pen;
            pen += adv;
            if ch == ' ' || at > viewport[0] + px || at + adv < -px {
                continue;
            }
            let (ix, bin) = if sub {
                let q = (at * 4.0).round();
                ((q / 4.0).floor(), (q as i64).rem_euclid(4) as u8)
            } else {
                (at.round(), 0)
            };
            let slot = match self.slot(face, ch, rpx, bin) {
                Ok(Some(s)) => s,
                Ok(None) => continue,
                Err(()) => return false,
            };
            out.push(Quad {
                rect: [
                    ix + slot.offset[0] * scale,
                    base + slot.offset[1] * scale,
                    slot.w as f32 * scale,
                    slot.h as f32 * scale,
                ],
                uv: [
                    slot.x as f32 * inv,
                    slot.y as f32 * inv,
                    (slot.x + slot.w) as f32 * inv,
                    (slot.y + slot.h) as f32 * inv,
                ],
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_cover_printable_ascii_and_ui_punctuation() {
        let mut c = GlyphCache::default();
        for face in Face::ALL {
            for b in 33u8..127 {
                assert!(
                    c.slot(face, b as char, 24.0, 0).unwrap().is_some(),
                    "{face:?} {}",
                    b as char
                );
            }
            for ch in ['\u{b7}', ELLIPSIS, '\u{d7}', '\u{203a}'] {
                assert_eq!(resolve(face, ch), ch, "{face:?} lacks {ch}");
            }
            assert!((0.6..0.8).contains(&cap_em(face)), "{}", cap_em(face));
        }
    }

    #[test]
    fn ui_faces_are_proportional_and_mono_is_not() {
        assert!(advance_em(Face::Regular, 'i') < advance_em(Face::Regular, 'm'));
        assert_eq!(advance_em(Face::Mono, 'i'), advance_em(Face::Mono, 'm'));
        let w = measure(Face::Regular, 10.0, "abc");
        assert!((measure(Face::Regular, 20.0, "abc") - 2.0 * w).abs() < 1e-4);
    }

    #[test]
    fn ellipsize_never_exceeds_the_width() {
        let s = "u_very_long_instance_name_0123456789";
        for w in [0.0, 3.0, 12.0, 40.0, 100.0, 1000.0] {
            let e = ellipsize(Face::Semibold, 13.0, s, w);
            assert!(measure(Face::Semibold, 13.0, &e) <= w + 0.1, "{w}: {e}");
        }
        assert_eq!(ellipsize(Face::Regular, 13.0, s, 1000.0), s);
        assert!(ellipsize(Face::Regular, 13.0, s, 60.0).ends_with(ELLIPSIS));
        assert_eq!(ellipsize(Face::Regular, 13.0, s, 1.0), "");
    }

    #[test]
    fn glyphs_are_rasterised_at_the_requested_size() {
        let mut c = GlyphCache::default();
        let mut q = Vec::new();
        for px in [9.0f32, 13.0, 19.5, 26.0, 150.0] {
            q.clear();
            assert!(c.layout(
                Face::Regular,
                "H",
                px,
                [10.3, 400.2],
                [800.0, 600.0],
                &mut q
            ));
            let h = q[0].rect[3] - 2.0 * PAD as f32;
            assert!(
                (h - cap_em(Face::Regular) * px).abs() <= 1.5,
                "{px}: cap {h}"
            );
            // 1:1 texel mapping: the quad has exactly the bitmap's size.
            let tw = (q[0].uv[2] - q[0].uv[0]) * c.size() as f32;
            assert!((q[0].rect[2] - tw).abs() < tw * 0.01 + 1e-3);
            // baseline snapped to a pixel row
            assert!((q[0].rect[1] - q[0].rect[1].round()).abs() < 0.05);
        }
    }

    #[test]
    fn edges_are_antialiased_not_binary() {
        let mut c = GlyphCache::default();
        let mut q = Vec::new();
        c.layout(
            Face::Regular,
            "O",
            20.0,
            [0.0, 30.0],
            [100.0, 100.0],
            &mut q,
        );
        let up = c.take_uploads();
        let p = &up[0].pixels;
        assert!(p.contains(&255), "solid core");
        assert!(
            p.iter().filter(|v| **v > 20 && **v < 235).count() > 10,
            "soft edge"
        );
    }

    #[test]
    fn full_atlas_is_reported_and_clear_recovers() {
        let mut c = GlyphCache::new(64);
        let mut q = Vec::new();
        let ok = c.layout(
            Face::Regular,
            "ABCDEFGHIJKLMNOP",
            32.0,
            [0.0, 40.0],
            [2000.0, 100.0],
            &mut q,
        );
        assert!(!ok);
        c.clear();
        assert!(c.layout(
            Face::Regular,
            "A",
            32.0,
            [0.0, 40.0],
            [100.0, 100.0],
            &mut q
        ));
    }

    #[test]
    fn offscreen_glyphs_are_not_rasterised() {
        let mut c = GlyphCache::default();
        let mut q = Vec::new();
        c.layout(
            Face::Regular,
            "abc",
            12.0,
            [-500.0, 20.0],
            [100.0, 100.0],
            &mut q,
        );
        assert!(q.is_empty() && c.is_empty());
    }
}
