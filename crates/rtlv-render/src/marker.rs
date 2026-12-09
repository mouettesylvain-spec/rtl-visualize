//! The "new" marker (ADR-0009): a screen-space overlay around the items an update added. It is a
//! dashed outline plus a "NEW" tag, so it does not rest on colour; it has a fixed minimum size on
//! screen and ignores LOD weights, so it is found at any zoom; it fades out and is then gone.
//! Pure placement; the renderer draws the result.

use crate::camera::Camera;
use crate::labels::{self, Label, overlaps};
use crate::morph;
use crate::scene::{EdgeInst, ItemKind, RectInst, Scene, seg, style};
use crate::text::{self, Face};
use std::collections::HashSet;

/// Lifetime of a marker, seconds; it is fully opaque for [`HOLD_SECS`] and then fades.
pub const MARK_SECS: f32 = 3.0;
pub const HOLD_SECS: f32 = 2.0;
/// Text of the tag.
pub const TAG_TEXT: &str = "NEW";
/// Tag text size, tag height, outline margin and minimum outline side, logical px.
const TEXT_PX: f32 = 10.5;
const TAG_H: f32 = 15.0;
const MARGIN: f32 = 4.0;
const MIN_SIDE: f32 = 18.0;
/// Most outlines drawn at once.
const MAX_MARKS: usize = 300;

/// Marker opacity `t` seconds after it was set.
pub fn alpha_at(t: f32) -> f32 {
    morph::ease((MARK_SECS - t) / (MARK_SECS - HOLD_SECS))
}

/// A set of items being marked. Items are remembered by their stable key, so the marker follows
/// them through re-layouts; items without a key only in the scene they were given for.
#[derive(Clone, Debug)]
pub struct Marked {
    keys: HashSet<u64>,
    generation: u64,
    ids: HashSet<u32>,
}

impl Marked {
    pub fn new(scene: &Scene, ids: impl IntoIterator<Item = u32>) -> Option<Marked> {
        let mut m = Marked {
            keys: HashSet::new(),
            generation: scene.generation,
            ids: HashSet::new(),
        };
        for id in ids {
            match scene.items.get(id as usize) {
                Some(i) if id != 0 && i.key != 0 => {
                    m.keys.insert(i.key);
                }
                Some(_) if id != 0 => {
                    m.ids.insert(id);
                }
                _ => {}
            }
        }
        (!m.keys.is_empty() || !m.ids.is_empty()).then_some(m)
    }

    /// Per item id of `scene`: is it marked?
    fn resolve(&self, scene: &Scene) -> Vec<bool> {
        scene
            .items
            .iter()
            .enumerate()
            .map(|(id, i)| {
                (i.key != 0 && self.keys.contains(&i.key))
                    || (scene.generation == self.generation && self.ids.contains(&(id as u32)))
            })
            .collect()
    }
}

/// Screen-space instances of the markers of one frame.
#[derive(Clone, Debug, Default)]
pub struct Placed {
    /// Outlines, then tag backgrounds.
    pub rects: Vec<RectInst>,
    /// Left end of the baseline of each tag text.
    pub texts: Vec<[f32; 2]>,
    /// Tag text size, physical px.
    pub px: f32,
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = (
        (a[0] + a[2]).max(b[0] + b[2]),
        (a[1] + a[3]).max(b[1] + b[3]),
    );
    [x0, y0, x1 - x0, y1 - y0]
}

fn segment_box(e: &EdgeInst) -> [f32; 4] {
    let [a, b, c, d] = e.p;
    [a.min(c), b.min(d), (a - c).abs(), (b - d).abs()]
}

fn contains(a: [f32; 4], b: [f32; 4]) -> bool {
    b[0] >= a[0] - 0.5
        && b[1] >= a[1] - 0.5
        && b[0] + b[2] <= a[0] + a[2] + 0.5
        && b[1] + b[3] <= a[1] + a[3] + 0.5
}

struct Mark {
    id: u32,
    /// Outline rects, screen px (a wire has one per straight piece).
    frames: Vec<[f32; 4]>,
    /// Frame the tag sits on.
    at: usize,
    wire: bool,
}

/// Places the markers of `marked` over the displayed instances (`rects`, `edges`: those of
/// `scene`, or of a running morph towards it) as seen by `cam`; `placed` are the frame's labels,
/// which tags avoid where they can. `t` is the marker age in seconds.
#[allow(clippy::too_many_arguments)]
pub fn place(
    marked: &Marked,
    scene: &Scene,
    rects: &[RectInst],
    edges: &[EdgeInst],
    placed: &[Label],
    cam: &Camera,
    t: f32,
) -> Placed {
    let ppp = cam.pixels_per_point();
    let alpha = alpha_at(t);
    let mut out = Placed {
        px: TEXT_PX * ppp,
        ..Default::default()
    };
    if alpha <= 0.0 {
        return out;
    }
    let on = marked.resolve(scene);
    let is_on = |id: u32| id != 0 && on.get(id as usize).copied().unwrap_or(false);
    let is_wire = |id: u32| {
        matches!(
            scene.items[id as usize].kind,
            ItemKind::Edge | ItemKind::BundleEdge
        )
    };
    let mut boxes: Vec<Option<[f32; 4]>> = vec![None; on.len()];
    let mut wires: Vec<Vec<[f32; 4]>> = vec![Vec::new(); on.len()];
    for r in rects.iter().filter(|r| is_on(r.id) && !is_wire(r.id)) {
        let b = &mut boxes[r.id as usize];
        *b = Some(b.map_or(r.rect, |b| union(b, r.rect)));
    }
    for e in edges.iter().filter(|e| is_on(e.id) && is_wire(e.id)) {
        if e.shape & seg::MASK != seg::ARC {
            wires[e.id as usize].push(segment_box(e));
        }
    }
    // marked modules without a rect of their own
    for m in &scene.modules {
        let id = m.id.0;
        if is_on(id) && boxes[id as usize].is_none() {
            boxes[id as usize] = Some(m.rect);
        }
    }

    let view = [0.0, 0.0, cam.viewport.x, cam.viewport.y];
    let frame = |r: [f32; 4]| {
        let s = labels::to_screen(cam, r);
        let w = (s[2] + 2.0 * MARGIN * ppp).max(MIN_SIDE * ppp);
        let h = (s[3] + 2.0 * MARGIN * ppp).max(MIN_SIDE * ppp);
        [s[0] + (s[2] - w) * 0.5, s[1] + (s[3] - h) * 0.5, w, h]
    };
    let mut marks: Vec<Mark> = Vec::new();
    for (id, b) in boxes.iter().enumerate() {
        if let Some(b) = b {
            let f = frame(*b);
            if overlaps(f, view, 0.0) {
                marks.push(Mark {
                    id: id as u32,
                    frames: vec![f],
                    at: 0,
                    wire: false,
                });
            }
        }
    }
    // an outline inside another one adds nothing: keep the outer
    let area = |m: &Mark| m.frames[0][2] * m.frames[0][3];
    marks.sort_by(|a, b| area(b).total_cmp(&area(a)).then(a.id.cmp(&b.id)));
    let mut kept: Vec<Mark> = Vec::new();
    for m in marks {
        if kept.len() < MAX_MARKS && !kept.iter().any(|k| contains(k.frames[0], m.frames[0])) {
            kept.push(m);
        }
    }
    for (id, w) in wires.iter().enumerate() {
        let frames: Vec<[f32; 4]> = w
            .iter()
            .map(|r| frame(*r))
            .filter(|f| overlaps(*f, view, 0.0))
            .collect();
        // tag on the longest piece in view
        let visible = |f: &[f32; 4]| {
            let w = (f[0] + f[2]).min(view[2]) - f[0].max(0.0);
            let h = (f[1] + f[3]).min(view[3]) - f[1].max(0.0);
            w.max(h)
        };
        let Some(at) = (0..frames.len()).max_by(|&a, &b| {
            visible(&frames[a])
                .total_cmp(&visible(&frames[b]))
                .then(b.cmp(&a))
        }) else {
            continue;
        };
        if kept.len() < MAX_MARKS {
            kept.push(Mark {
                id: id as u32,
                frames,
                at,
                wire: true,
            });
        }
    }

    let instance = |rect: [f32; 4], radius: f32, st: u32, id: u32| RectInst {
        rect,
        radius,
        kind: morph::with_alpha(0.0, alpha),
        id,
        style: style::SCREEN + st,
        ..Default::default()
    };
    for m in &kept {
        for f in &m.frames {
            out.rects
                .push(instance(*f, 6.0 * ppp, style::NEW_OUTLINE, m.id));
        }
    }
    let (tw, th) = (
        text::measure(Face::Semibold, out.px, TAG_TEXT) + 9.0 * ppp,
        TAG_H * ppp,
    );
    let mut tags: Vec<[f32; 4]> = Vec::new();
    for m in &kept {
        let f = m.frames[m.at];
        let (right, top, bottom) = (f[0] + f[2], f[1], f[1] + f[3]);
        let above = |x: f32| [x, top - th + 2.0 * ppp];
        let beside = |x: f32| [x, f[1] + (f[3] - th) * 0.5];
        let candidates = if m.wire {
            let c = f[0] + (f[2] - tw) * 0.5;
            vec![above(c), [c, bottom - 2.0 * ppp], beside(right)]
        } else if f[3] < 36.0 * ppp {
            vec![
                beside(right + 2.0 * ppp),
                beside(f[0] - tw - 2.0 * ppp),
                above(right - tw),
                [right - tw, bottom - 2.0 * ppp],
            ]
        } else {
            vec![
                above(right - tw - 6.0 * ppp),
                above(f[0] + 6.0 * ppp),
                [right - tw - 6.0 * ppp, bottom - 2.0 * ppp],
                [right - tw - 4.0 * ppp, top + 4.0 * ppp],
            ]
        };
        // kept inside the viewport (a large new box may reach beyond it)
        let clamped: Vec<[f32; 4]> = candidates
            .into_iter()
            .map(|[x, y]| {
                [
                    x.clamp(0.0, (view[2] - tw).max(0.0)).round(),
                    y.clamp(0.0, (view[3] - th).max(0.0)).round(),
                    tw.round(),
                    th.round(),
                ]
            })
            .collect();
        let free = |r: &[f32; 4]| !tags.iter().any(|t| overlaps(*r, *t, 0.5));
        let clear = |r: &[f32; 4]| !placed.iter().any(|l| overlaps(*r, l.area(), 0.5));
        let Some(r) = clamped
            .iter()
            .find(|r| free(r) && clear(r))
            .or_else(|| clamped.iter().find(|r| free(r)))
        else {
            continue; // its outline still marks it
        };
        tags.push(*r);
        out.rects
            .push(instance(*r, 4.0 * ppp, style::NEW_TAG, m.id));
        out.texts.push([
            r[0] + 4.5 * ppp,
            (r[1] + r[3] * 0.5 + text::cap_em(Face::Semibold) * out.px * 0.5).round(),
        ]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Id;

    fn scene() -> (Scene, Id, Id, Id) {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 800.0, 500.0]);
        let root = s.add_module("r", Some(top), 1, [0.0, 0.0, 800.0, 500.0]);
        let b = s.add_module("b", Some(root), 2, [100.0, 100.0, 200.0, 150.0]);
        let b = s.modules[b].id;
        let port = s.new_item(ItemKind::Port, "p", root);
        let wire = s.new_item(ItemKind::Edge, "w", root);
        s.set_key(b, 5);
        s.set_key(wire, 6);
        for (id, r) in [
            (b, [100.0, 100.0, 200.0, 150.0]),
            (port, [110.0, 150.0, 40.0, 12.0]),
        ] {
            s.push_rect(RectInst {
                rect: r,
                id: id.0,
                owner: root as u32,
                layer: 2.0,
                ..Default::default()
            });
        }
        s.push_wire(
            &[(300.0, 180.0), (500.0, 180.0), (500.0, 300.0)],
            8.0,
            EdgeInst {
                id: wire.0,
                owner: root as u32,
                layer: 2.0,
                ..Default::default()
            },
        );
        s.finish();
        (s, b, port, wire)
    }

    fn run(m: &Marked, s: &Scene, cam: &Camera, t: f32) -> Placed {
        place(m, s, &s.rects, &s.edges, &[], cam, t)
    }

    #[test]
    fn alpha_holds_then_fades_to_nothing() {
        assert_eq!(alpha_at(0.0), 1.0);
        assert_eq!(alpha_at(HOLD_SECS), 1.0);
        let mid = alpha_at(2.5);
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(alpha_at(MARK_SECS), 0.0);
        assert_eq!(alpha_at(99.0), 0.0);
    }

    #[test]
    fn outlines_and_tags_for_boxes_and_wires_at_any_zoom() {
        let (s, b, port, wire) = scene();
        let m = Marked::new(&s, [b.0, wire.0]).unwrap();
        let mut cam = Camera::new(&s, [800.0, 500.0]);
        for zoom in [0.05, 0.3, 1.0, 3.0] {
            cam.zoom = zoom;
            cam.target = glam::Vec2::new(300.0, 180.0);
            let p = run(&m, &s, &cam, 0.0);
            let of = |st: u32, id: Id| {
                p.rects
                    .iter()
                    .filter(|r| r.style == style::SCREEN + st && r.id == id.0)
                    .count()
            };
            assert_eq!(of(style::NEW_OUTLINE, b), 1, "{zoom}");
            // at 3x the far wire piece is out of view
            let pieces = if zoom < 2.0 { 2 } else { 1 };
            assert_eq!(of(style::NEW_OUTLINE, wire), pieces, "{zoom}");
            assert_eq!(of(style::NEW_OUTLINE, port), 0);
            assert!(!p.texts.is_empty(), "tagged at {zoom}");
            for r in &p.rects {
                assert!(r.rect[2] >= 14.0 && r.rect[3] >= 14.0, "{:?}", r.rect);
            }
            for (i, a) in p.rects.iter().enumerate() {
                for c in &p.rects[i + 1..] {
                    if a.style == style::SCREEN + style::NEW_TAG && c.style == a.style {
                        assert!(!overlaps(a.rect, c.rect, 0.5), "tags overlap");
                    }
                }
            }
        }
        assert!(run(&m, &s, &cam, MARK_SECS).rects.is_empty());
    }

    #[test]
    fn nested_outlines_merge_and_keys_follow_rebuilds() {
        let (s, b, port, _) = scene();
        let cam = Camera::new(&s, [800.0, 500.0]);
        let both = Marked::new(&s, [b.0, port.0]).unwrap();
        assert_eq!(run(&both, &s, &cam, 0.0).texts.len(), 1, "port inside box");
        // a rebuilt scene: the keyed box is still found, the keyless port is not
        let mut again = scene().0;
        assert_ne!(again.generation, s.generation);
        assert_eq!(run(&both, &again, &cam, 0.0).texts.len(), 1);
        let only_port = Marked::new(&s, [port.0]).unwrap();
        assert_eq!(run(&only_port, &s, &cam, 0.0).texts.len(), 1);
        assert!(run(&only_port, &again, &cam, 0.0).rects.is_empty());
        again.finish();
        assert!(Marked::new(&s, [0, 9999]).is_none());
    }
}
