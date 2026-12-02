//! Scene-swap animation (expand / collapse and other re-layouts). Items are matched between the
//! two scenes through [`crate::scene::Item::key`]: matched geometry and labels interpolate, new
//! ones fade in, removed ones fade out (<= `DURATION`, no popping). Instance opacity travels in
//! the fractional part of the `kind` field (`kind + 0.99 * alpha`), which the shaders decode.

use crate::scene::{EdgeInst, Id, LayerRanges, RectInst, Scene, TextRun, ranges};
use std::collections::HashMap;
use std::hash::Hash;

/// Transition length in seconds (brief: <= 200 ms).
pub const DURATION: f32 = 0.2;

/// Retained instance data of a scene (enough to morph away from it).
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub generation: u64,
    pub origin: [f64; 2],
    pub rects: Vec<RectInst>,
    pub edges: Vec<EdgeInst>,
    pub runs: Vec<TextRun>,
    /// Stable key per item id.
    pub keys: Vec<u64>,
    /// Module keys by module index (owner remapping).
    pub module_keys: Vec<u64>,
}

impl Snapshot {
    pub fn of(s: &Scene) -> Snapshot {
        Snapshot {
            generation: s.generation,
            origin: s.origin,
            rects: s.rects.clone(),
            edges: s.edges.clone(),
            runs: s.text_runs.clone(),
            keys: (0..s.items.len() as u32).map(|i| s.key_of(i)).collect(),
            module_keys: s.modules.iter().map(|m| s.key_of(m.id.0)).collect(),
        }
    }

    fn key(&self, id: u32) -> u64 {
        self.keys.get(id as usize).copied().unwrap_or(0)
    }
}

/// Blended instance arrays, sorted by layer, ready for upload / label placement.
#[derive(Clone, Debug, Default)]
pub struct Blended {
    pub rects: Vec<RectInst>,
    pub edges: Vec<EdgeInst>,
    pub runs: Vec<TextRun>,
    pub layers: LayerRanges,
}

/// Packs an instance opacity into a `kind` value.
pub fn with_alpha(kind: f32, alpha: f32) -> f32 {
    let a = alpha.clamp(0.0, 1.0);
    if a >= 1.0 {
        kind
    } else {
        kind.floor() + 0.99 * a.max(0.005)
    }
}

/// Decodes the opacity of a packed `kind` (1.0 for plain kinds).
pub fn alpha_of(kind: f32) -> f32 {
    let f = kind - kind.floor();
    if f > 0.0 { (f / 0.99).min(1.0) } else { 1.0 }
}

pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Opacity of text that disappears / appears at progress `e`. Old text is gone before new text
/// shows, so the two never print over each other.
pub fn outgoing_text(e: f32) -> f32 {
    ease(1.0 - e / 0.42)
}

pub fn incoming_text(e: f32) -> f32 {
    ease((e - 0.55) / 0.45)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| lerp(a[i], b[i], t))
}

/// FIFO matching of old items by key.
struct Matcher<K> {
    map: HashMap<K, Vec<usize>>,
    used: Vec<bool>,
}

impl<K: Hash + Eq> Matcher<K> {
    fn new(keys: impl Iterator<Item = K>) -> Self {
        let mut map: HashMap<K, Vec<usize>> = HashMap::new();
        let mut n = 0;
        for (i, k) in keys.enumerate() {
            map.entry(k).or_default().push(i);
            n += 1;
        }
        for v in map.values_mut() {
            v.reverse();
        }
        Matcher {
            map,
            used: vec![false; n],
        }
    }
    fn take(&mut self, k: &K) -> Option<usize> {
        let i = self.map.get_mut(k)?.pop()?;
        self.used[i] = true;
        Some(i)
    }
}

fn text_key(key: u64, t: &TextRun) -> (u64, &str, u32, [u32; 2]) {
    // anonymous runs only match when they stay in place
    let at = if t.id == 0 {
        [t.pos[0].to_bits(), t.pos[1].to_bits()]
    } else {
        [0; 2]
    };
    (key, t.text.as_str(), t.show as u32, at)
}

/// Blends `from` into `to` at eased progress `e` in [0, 1].
pub fn blend(from: &Snapshot, to: &Scene, e: f32) -> Blended {
    let e = e.clamp(0.0, 1.0);
    let shift = [
        (from.origin[0] - to.origin[0]) as f32,
        (from.origin[1] - to.origin[1]) as f32,
    ];
    let moved = |r: [f32; 4]| [r[0] + shift[0], r[1] + shift[1], r[2], r[3]];
    let moved_p = |p: [f32; 4]| {
        [
            p[0] + shift[0],
            p[1] + shift[1],
            p[2] + shift[0],
            p[3] + shift[1],
        ]
    };
    let owner_map: HashMap<u64, u32> = to
        .modules
        .iter()
        .enumerate()
        .map(|(i, m)| (to.key_of(m.id.0), i as u32))
        .collect();
    let fallback = if to.modules.len() > 1 { 1 } else { 0 };
    let map_owner = |o: u32| -> u32 {
        from.module_keys
            .get(o as usize)
            .and_then(|k| owner_map.get(k))
            .copied()
            .unwrap_or(fallback)
    };
    let id_key = |snap_key: u64, id: u32| if id == 0 { 0 } else { snap_key };

    // ---- rects
    let mut m = Matcher::new(
        from.rects
            .iter()
            .map(|r| (id_key(from.key(r.id), r.id), r.style, r.kind as u32)),
    );
    let mut rects = Vec::with_capacity(to.rects.len());
    for r in &to.rects {
        let mut out = *r;
        match m.take(&(id_key(to.key_of(r.id), r.id), r.style, r.kind as u32)) {
            Some(i) => {
                let o = &from.rects[i];
                out.rect = lerp4(moved(o.rect), r.rect, e);
                out.radius = lerp(o.radius, r.radius, e);
                out.param = lerp(o.param, r.param, e);
            }
            None => out.kind = with_alpha(r.kind, e),
        }
        rects.push(out);
    }
    if e < 1.0 {
        for (i, o) in from.rects.iter().enumerate() {
            if !m.used[i] {
                let mut out = *o;
                out.rect = moved(o.rect);
                out.kind = with_alpha(o.kind, 1.0 - e);
                out.owner = map_owner(o.owner);
                out.id = 0;
                rects.push(out);
            }
        }
    }

    // ---- edges (segments of one item match by ordinal and shape)
    let mut m = Matcher::new(
        from.edges
            .iter()
            .map(|r| (id_key(from.key(r.id), r.id), r.shape)),
    );
    let mut edges = Vec::with_capacity(to.edges.len());
    for r in &to.edges {
        let mut out = *r;
        match m.take(&(id_key(to.key_of(r.id), r.id), r.shape)) {
            Some(i) => {
                let o = &from.edges[i];
                out.p = lerp4(moved_p(o.p), r.p, e);
                out.ctr = std::array::from_fn(|k| lerp(o.ctr[k] + shift[k], r.ctr[k], e));
                out.width = lerp(o.width, r.width, e);
                out.dist = lerp(o.dist, r.dist, e);
            }
            None => out.kind = with_alpha(r.kind, e),
        }
        edges.push(out);
    }
    if e < 1.0 {
        for (i, o) in from.edges.iter().enumerate() {
            if !m.used[i] {
                let mut out = *o;
                out.p = moved_p(o.p);
                out.ctr = [o.ctr[0] + shift[0], o.ctr[1] + shift[1]];
                out.kind = with_alpha(o.kind, 1.0 - e);
                out.owner = map_owner(o.owner);
                out.id = 0;
                edges.push(out);
            }
        }
    }

    // ---- labels
    let mut m = Matcher::new(
        from.runs
            .iter()
            .map(|t| text_key(id_key(from.key(t.id), t.id), t)),
    );
    let mut runs = Vec::with_capacity(to.text_runs.len());
    for t in &to.text_runs {
        let mut out = t.clone();
        match m.take(&text_key(id_key(to.key_of(t.id), t.id), t)) {
            Some(i) => {
                let o = &from.runs[i];
                out.pos = std::array::from_fn(|k| lerp(o.pos[k] + shift[k], t.pos[k], e));
                out.size = lerp(o.size, t.size, e);
                out.far = t.far.map(|f| {
                    let was = o.far.unwrap_or(f);
                    crate::scene::Far {
                        pos: std::array::from_fn(|k| lerp(was.pos[k] + shift[k], f.pos[k], e)),
                        size: lerp(was.size, f.size, e),
                    }
                });
                out.clip = lerp4(moved(o.clip), t.clip, e);
            }
            None => out.alpha = t.alpha * incoming_text(e),
        }
        runs.push(out);
    }
    if e < 1.0 {
        for (i, o) in from.runs.iter().enumerate() {
            if !m.used[i] {
                let mut out = o.clone();
                out.pos = [o.pos[0] + shift[0], o.pos[1] + shift[1]];
                out.clip = moved(o.clip);
                out.far = o.far.map(|f| crate::scene::Far {
                    pos: [f.pos[0] + shift[0], f.pos[1] + shift[1]],
                    ..f
                });
                out.alpha = o.alpha * outgoing_text(e);
                out.owner = map_owner(o.owner);
                out.id = Id(0).0;
                runs.push(out);
            }
        }
    }

    rects.sort_by(|a, b| a.layer.total_cmp(&b.layer));
    edges.sort_by(|a, b| a.layer.total_cmp(&b.layer));
    runs.sort_by_key(|t| t.layer);
    let n = rects
        .iter()
        .map(|r| r.layer)
        .chain(edges.iter().map(|r| r.layer))
        .chain(runs.iter().map(|r| r.layer as f32))
        .fold(to.max_layer as f32, f32::max) as usize
        + 1;
    let layers = LayerRanges {
        rects: ranges(&rects.iter().map(|r| r.layer).collect::<Vec<_>>(), n),
        edges: ranges(&edges.iter().map(|r| r.layer).collect::<Vec<_>>(), n),
        texts: ranges(&runs.iter().map(|r| r.layer as f32).collect::<Vec<_>>(), n),
    };
    Blended {
        rects,
        edges,
        runs,
        layers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lod::kind;

    /// Items are identified by their key, whatever numeric ids they get.
    fn scene(boxes: &[(u64, [f32; 4])], with_text: bool) -> Scene {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 400.0, 400.0]);
        let root = s.add_module("root", Some(top), 1, [0.0, 0.0, 400.0, 400.0]);
        for (key, r) in boxes {
            let m = s.add_module(&format!("m{key}"), Some(root), 2, *r);
            s.set_key(s.modules[m].id, *key);
            s.push_rect(RectInst {
                rect: *r,
                radius: 2.0,
                layer: 2.0,
                kind: kind::BOX as f32,
                id: s.modules[m].id.0,
                owner: root as u32,
                ..Default::default()
            });
            s.push_edge(EdgeInst {
                p: [r[0], r[1], r[0] + r[2], r[1]],
                width: 1.0,
                layer: 2.0,
                kind: kind::SIGNAL_EDGE as f32,
                id: s.modules[m].id.0,
                owner: root as u32,
                ..Default::default()
            });
        }
        if with_text {
            s.push_text(TextRun {
                text: "ab".into(),
                pos: [5.0, 5.0],
                layer: 2,
                owner: root as u32,
                ..Default::default()
            });
        }
        s.finish();
        s
    }

    fn pair() -> (Scene, Scene) {
        let a = scene(
            &[
                (1, [10.0, 10.0, 50.0, 50.0]),
                (2, [100.0, 10.0, 50.0, 50.0]),
            ],
            true,
        );
        // key 1 moves although its numeric id differs, key 2 goes, key 3 appears
        let b = scene(
            &[
                (3, [200.0, 200.0, 30.0, 30.0]),
                (1, [60.0, 40.0, 80.0, 70.0]),
            ],
            false,
        );
        (a, b)
    }

    #[test]
    fn packed_alpha_roundtrips() {
        for k in 0..10 {
            assert_eq!(alpha_of(k as f32), 1.0);
            for a in [0.01f32, 0.3, 0.5, 0.99] {
                let p = with_alpha(k as f32, a);
                assert_eq!(p.floor() as u32, k);
                assert!((alpha_of(p) - a).abs() < 0.02, "{k} {a}");
            }
        }
        assert_eq!(with_alpha(3.0, 1.0), 3.0);
    }

    #[test]
    fn endpoints_start_at_old_and_end_at_new() {
        let (a, b) = pair();
        let from = Snapshot::of(&a);
        let idb = b.modules[3].id.0;
        assert_ne!(idb, a.modules[2].id.0, "numeric ids differ");
        let find = |bl: &Blended| bl.rects.iter().find(|r| r.id == idb).copied().unwrap();
        let at0 = blend(&from, &b, 0.0);
        assert_eq!(find(&at0).rect, [10.0, 10.0, 50.0, 50.0]);
        let at1 = blend(&from, &b, 1.0);
        assert_eq!(find(&at1).rect, [60.0, 40.0, 80.0, 70.0]);
        // At e = 1 the blended set is exactly the new scene.
        assert_eq!(at1.rects, b.rects);
        assert_eq!(at1.edges, b.edges);
        assert_eq!(at1.runs, b.text_runs);
        // At e = 0 new-only items are (almost) transparent, removed ones fully opaque.
        let new_only = at0.rects.iter().find(|r| r.rect[0] == 200.0).unwrap();
        assert!(alpha_of(new_only.kind) < 0.01);
        let old_only = at0.rects.iter().find(|r| r.rect[0] == 100.0).unwrap();
        assert_eq!(alpha_of(old_only.kind), 1.0);
        assert_eq!(old_only.id, 0, "removed items are not pickable");
        assert!(
            at0.runs.iter().all(|g| g.alpha == 1.0),
            "old text fully visible"
        );
    }

    #[test]
    fn no_popping_across_the_sweep() {
        let (a, b) = pair();
        let from = Snapshot::of(&a);
        let idb = b.modules[3].id.0;
        let steps = 90;
        let mut prev = blend(&from, &b, 0.0);
        let mut prev_x = prev.rects.iter().find(|r| r.id == idb).unwrap().rect[0];
        for i in 1..=steps {
            let cur = blend(&from, &b, ease(i as f32 / steps as f32));
            let x = cur.rects.iter().find(|r| r.id == idb).unwrap().rect[0];
            assert!(x >= prev_x - 1e-4, "monotonic");
            assert!(x - prev_x < 0.06 * 50.0, "step {i} moved {}", x - prev_x);
            prev_x = x;
            for (x0, rising) in [(100.0f32, false), (200.0, true)] {
                let al = |bl: &Blended| {
                    bl.rects
                        .iter()
                        .find(|r| r.rect[0] == x0)
                        .map(|r| alpha_of(r.kind))
                };
                let (p, c) = (al(&prev).unwrap_or(0.0), al(&cur).unwrap_or(0.0));
                assert!((c - p).abs() < 0.08, "alpha jump {p}->{c} at {i}");
                if rising {
                    assert!(c + 1e-4 >= p);
                } else {
                    assert!(c <= p + 1e-4);
                }
            }
            prev = cur;
        }
    }

    #[test]
    fn old_and_new_text_are_never_visible_together() {
        for i in 0..=200 {
            let e = i as f32 / 200.0;
            assert!(outgoing_text(e) == 0.0 || incoming_text(e) == 0.0, "{e}");
        }
        assert_eq!((outgoing_text(0.0), incoming_text(1.0)), (1.0, 1.0));
    }

    #[test]
    fn identical_scenes_blend_to_themselves() {
        let a = scene(&[(1, [10.0, 10.0, 50.0, 50.0])], true);
        let from = Snapshot::of(&a);
        for e in [0.0, 0.3, 0.7, 1.0] {
            let bl = blend(&from, &a, e);
            assert_eq!(bl.rects, a.rects);
            assert_eq!(
                bl.runs, a.text_runs,
                "unchanged text neither fades nor doubles"
            );
        }
    }

    #[test]
    fn owner_of_removed_items_is_remapped_into_new_module_table() {
        let (a, b) = pair();
        let bl = blend(&Snapshot::of(&a), &b, 0.5);
        assert!(
            bl.rects
                .iter()
                .all(|r| (r.owner as usize) < b.modules.len())
        );
        assert!(bl.runs.iter().all(|g| (g.owner as usize) < b.modules.len()));
        assert_eq!(bl.layers.rects.len(), (b.max_layer + 1) as usize);
    }
}
