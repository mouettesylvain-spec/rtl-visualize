//! Renderer-facing scene: flat instance arrays sorted by layer, plus the module tree that the
//! camera and LOD logic need. Built by `rtlv-scene` (or [`crate::demo`]).

use crate::lod::kind;
use crate::text::{self, Face};
use bytemuck::{Pod, Zeroable};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

/// Opaque pick id. `Id(0)` is "nothing".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Module,
    Port,
    Bundle,
    Edge,
    BundleEdge,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: ItemKind,
    pub name: String,
    /// Module that owns the item (the module itself for `ItemKind::Module`).
    pub module: usize,
    /// Identity that survives scene rebuilds (hash of the instance path / net name); drives the
    /// swap animation and [`crate::Camera::transition`]. 0 = none (the numeric id is used).
    pub key: u64,
}

/// Visual style of a [`RectInst`].
pub mod style {
    /// Module card: soft shadow, header band of height `param` (0 = no header).
    pub const CARD: u32 = 0;
    /// Container of the focus module: faint fill and hairline border.
    pub const FRAME: u32 = 1;
    /// Unresolved module: dashed card.
    pub const GHOST: u32 = 2;
    /// Round port dot; `accent` is a colour token (see [`crate::scene::paint`]). On a boundary
    /// tag (also for [`SOCKET`]) `param` is the tag height: the pin leaves together with it.
    pub const PORT: u32 = 3;
    /// Pill-shaped bundle socket (multi-wire connector).
    pub const SOCKET: u32 = 4;
    /// Tinted pill (parameter chip, count badge).
    pub const CHIP: u32 = 5;
    /// Invisible hit area that tints on hover / selection / highlight.
    pub const ROW: u32 = 6;
    /// Boundary port tag.
    pub const TAG: u32 = 7;
    /// Solid colour swatch or dot.
    pub const SWATCH: u32 = 8;
    /// Rubber-band selection rectangle (screen overlay).
    pub const RUBBER: u32 = 9;
    /// Dashed outline of the "new" marker (screen overlay, see [`crate::marker`]).
    pub const NEW_OUTLINE: u32 = 10;
    /// Tag behind the "NEW" text (screen overlay).
    pub const NEW_TAG: u32 = 11;
    /// Warning marker of an unconnected item: a triangle in the warning colour inside the
    /// square `rect`. `param` 0: filled (all of the item), 1: hollow (part of it). With
    /// `kind::BOX` it stays at every zoom and never gets smaller than a few pixels.
    pub const WARN_MARK: u32 = 12;
    /// Quiet marker of something unused: a diamond in the dim text colour, `param` as for
    /// [`WARN_MARK`].
    pub const DIM_MARK: u32 = 13;
    /// Card with a dashed border (testbench component created only under a condition).
    pub const DASHED: u32 = 14;
    /// Card with a dotted border (testbench component seen only in the simulator dump).
    pub const DOTTED: u32 = 15;
    /// Added to a style: `rect` is given in physical screen pixels (renderer overlays).
    pub const SCREEN: u32 = 100;
}

/// Colour tokens used by `accent` (ports, sockets, chips, swatches, wires) and text colours.
pub mod paint {
    /// Primary text.
    pub const TEXT: u32 = 0;
    pub const TEXT_DIM: u32 = 1;
    pub const WIRE: u32 = 2;
    /// Unconnected port: hollow dot.
    pub const HOLLOW: u32 = 3;
    pub const BUNDLE: u32 = 16;
    pub const ACCENT: u32 = 32;
    /// Testbench component kinds (`Theme::tb_kind`, order of `theme::TB_KINDS`). On a card
    /// (`style::CARD`, `DASHED`, `DOTTED`, `GHOST`) it is the card accent.
    pub const TB_KIND: u32 = 48;

    pub fn tb_kind(i: u32) -> u32 {
        TB_KIND + i % 10
    }
    pub fn bundle(i: u32) -> u32 {
        BUNDLE + i % 4
    }
    pub fn accent(i: u32) -> u32 {
        ACCENT + i % 8
    }
}

/// Rounded rectangle instance (card, port, socket, chip...). 48 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable, PartialEq)]
pub struct RectInst {
    /// x, y (top-left), w, h in world units.
    pub rect: [f32; 4],
    pub radius: f32,
    /// Hierarchy layer of the item.
    pub layer: f32,
    /// `lod::kind::*`.
    pub kind: f32,
    /// Accent index for cards (hierarchy depth / module colour), colour token otherwise.
    pub accent: f32,
    pub id: u32,
    /// Index of the container module whose LOD/alpha controls this item.
    pub owner: u32,
    /// `style::*`.
    pub style: u32,
    /// Style parameter (card: header height in world units).
    pub param: f32,
}

/// Wire segment shapes.
pub mod seg {
    /// Straight segment with round caps.
    pub const CAPSULE: u32 = 0;
    /// Straight segment cut square at both ends (joins arcs without overlap).
    pub const BUTT: u32 = 1;
    /// Quarter circle from `p[0..2]` to `p[2..4]`; `ctr` is the circle centre.
    pub const ARC: u32 = 2;
    /// Bits of the shape proper; the others are pattern flags.
    pub const MASK: u32 = 3;
    /// Flag: dashed stroke (pattern runs along the wire).
    pub const DASHED: u32 = 4;
    /// Flag: dotted stroke.
    pub const DOTTED: u32 = 8;
}

/// One wire segment. 56 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable, PartialEq)]
pub struct EdgeInst {
    /// x0, y0, x1, y1.
    pub p: [f32; 4],
    pub width: f32,
    pub layer: f32,
    pub kind: f32,
    /// Colour token (`paint`): 0 = default wire colour of the kind.
    pub accent: f32,
    pub id: u32,
    pub owner: u32,
    /// `seg::*`.
    pub shape: u32,
    /// Distance along the wire at `p[0..2]` (flow animation).
    pub dist: f32,
    pub ctr: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Zoom-dependent visibility of a text run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    Always,
    /// Close-up text (port names, headers): hidden when zoomed far out.
    Detail,
    /// Large far-zoom titles: replaced by the `Detail` text when zooming in.
    Overview,
}

/// Centred pose a title takes when zoomed far out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Far {
    /// Centre of the text: x and the vertical centre of the capitals, world units.
    pub pos: [f32; 2],
    /// Em size in world units.
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    /// Anchor x (see `align`) and the vertical centre of the capitals, world units.
    pub pos: [f32; 2],
    /// Em size in world units.
    pub size: f32,
    pub face: Face,
    pub align: Align,
    /// Maximum width in world units; longer text is ellipsized by [`Scene::push_text`]. 0 = none.
    pub max_w: f32,
    /// World box the label belongs to (`w == 0`: none).
    pub clip: [f32; 4],
    /// Colour token (`paint`).
    pub color: u32,
    pub show: Show,
    /// Names that must stay readable (card titles, boundary ports): never drawn below the
    /// legible size, ellipsized at run time into `clip`, hidden only when `clip` cannot hold a
    /// line of text at all. `show` is ignored.
    pub keep: bool,
    /// With `keep`: the title slides between this pose (far) and `pos`/`size` (close up), so
    /// there is always exactly one copy of it.
    pub far: Option<Far>,
    /// Floating label: never drawn smaller than this many logical pixels per em, and dropped
    /// when it would collide with a card or another label. 0 = scales with the world.
    pub min_px: f32,
    /// Draw a pill behind the text, bordered in the text colour.
    pub pill: bool,
    /// Slanted glyphs (synthetic italic).
    pub italic: bool,
    /// Item the label belongs to (pill hover state, swap animation). 0 = none.
    pub id: u32,
    pub layer: u32,
    /// `lod::kind::*`.
    pub kind: u32,
    pub owner: u32,
    pub alpha: f32,
}

impl Default for TextRun {
    fn default() -> Self {
        TextRun {
            text: String::new(),
            pos: [0.0; 2],
            size: 12.0,
            face: Face::Regular,
            align: Align::Left,
            max_w: 0.0,
            clip: [0.0; 4],
            color: paint::TEXT,
            show: Show::Always,
            keep: false,
            far: None,
            min_px: 0.0,
            pill: false,
            italic: false,
            id: 0,
            layer: 0,
            kind: kind::NAME_TEXT,
            owner: 0,
            alpha: 1.0,
        }
    }
}

impl TextRun {
    /// Line box `[x, y, w, h]` in world units (ignoring `min_px`).
    pub fn bounds(&self) -> [f32; 4] {
        let w = text::measure(self.face, self.size, &self.text);
        let x = match self.align {
            Align::Left => self.pos[0],
            Align::Center => self.pos[0] - w * 0.5,
            Align::Right => self.pos[0] - w,
        };
        let base = self.pos[1] + text::cap_em(self.face) * self.size * 0.5;
        [
            x,
            base - text::ASCENT_EM * self.size,
            w,
            (text::ASCENT_EM + text::DESCENT_EM) * self.size,
        ]
    }
}

#[derive(Clone, Debug)]
pub struct ModuleNode {
    pub id: Id,
    pub name: String,
    pub parent: Option<usize>,
    /// Layer on which this module's box is drawn (== depth + 1; index 0 is the synthetic top).
    pub layer: u32,
    /// x, y, w, h in world units (absolute).
    pub rect: [f32; 4],
    pub children: Vec<usize>,
    /// Mean child box width (drives the container's LOD).
    pub child_w: f32,
    /// Number of instances owned by this container, per `lod::kind`.
    pub counts: [u32; kind::COUNT],
    /// Bit `l` set: this container owns instances on layer `l` (capped at 63).
    pub layer_mask: u64,
}

#[derive(Default, Clone, Debug)]
pub struct LayerRanges {
    pub rects: Vec<Range<u32>>,
    pub edges: Vec<Range<u32>>,
    pub texts: Vec<Range<u32>>,
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// Absolute (f64) world position of the scene's local (0, 0). All instance and module
    /// coordinates are relative to it, so large designs can be built around a nearby origin.
    pub origin: [f64; 2],
    /// Changes whenever the instance arrays change; the renderer re-uploads on mismatch.
    pub generation: u64,
    pub rects: Vec<RectInst>,
    pub edges: Vec<EdgeInst>,
    pub text_runs: Vec<TextRun>,
    /// Indexed by `Id.0`; entry 0 is a dummy.
    pub items: Vec<Item>,
    /// Index 0 is a synthetic "top" container whose only child (index 1) is the root module.
    pub modules: Vec<ModuleNode>,
    pub layers: LayerRanges,
    pub max_layer: u32,
    /// A frame of a running drag: shown as it is, without the swap animation.
    pub live: bool,
    /// Lowest zoom (logical px per world unit) at which every box and boundary tag still shows
    /// its name; 0 = any. See [`crate::Camera::fit_legible`].
    pub legible_zoom: f32,
}

impl Scene {
    pub fn new() -> Self {
        let mut s = Scene::default();
        s.items.push(Item {
            kind: ItemKind::Module,
            name: String::new(),
            module: 0,
            key: 0,
        });
        s
    }

    pub fn new_item(&mut self, kind: ItemKind, name: impl Into<String>, module: usize) -> Id {
        self.items.push(Item {
            kind,
            name: name.into(),
            module,
            key: 0,
        });
        Id((self.items.len() - 1) as u32)
    }

    /// Sets the rebuild-stable identity of an item.
    pub fn set_key(&mut self, id: Id, key: u64) {
        if let Some(i) = self.items.get_mut(id.0 as usize) {
            i.key = key;
        }
    }

    /// Stable identity of `id`: its key, or one derived from the numeric id.
    pub fn key_of(&self, id: u32) -> u64 {
        match self.items.get(id as usize) {
            Some(i) if i.key != 0 => i.key,
            _ => (1 << 63) | id as u64,
        }
    }

    /// Adds a module node (and its pick id). `rect` is absolute.
    pub fn add_module(
        &mut self,
        name: &str,
        parent: Option<usize>,
        layer: u32,
        rect: [f32; 4],
    ) -> usize {
        let idx = self.modules.len();
        let id = self.new_item(ItemKind::Module, name, idx);
        self.modules.push(ModuleNode {
            id,
            name: name.to_string(),
            parent,
            layer,
            rect,
            children: Vec::new(),
            child_w: rect[2],
            counts: [0; kind::COUNT],
            layer_mask: 0,
        });
        if let Some(p) = parent {
            self.modules[p].children.push(idx);
        }
        idx
    }

    fn count(&mut self, owner: u32, kind: u32, layer: u32, n: u32) {
        let m = &mut self.modules[owner as usize];
        m.counts[kind as usize] += n;
        m.layer_mask |= 1 << layer.min(63);
    }

    pub fn push_rect(&mut self, r: RectInst) {
        self.count(r.owner, r.kind as u32, r.layer as u32, 1);
        self.rects.push(r);
    }

    pub fn push_edge(&mut self, e: EdgeInst) {
        self.count(e.owner, e.kind as u32, e.layer as u32, 1);
        self.edges.push(e);
    }

    /// Adds a text run, ellipsizing it to `max_w`. Runs that end up empty are dropped.
    pub fn push_text(&mut self, mut run: TextRun) {
        // sliding titles are fitted per frame: their room differs between the two poses
        if run.max_w > 0.0 && run.far.is_none() {
            let fitted = text::ellipsize(run.face, run.size, &run.text, run.max_w).into_owned();
            run.text = fitted;
        }
        if run.text.is_empty() {
            return;
        }
        let n = run.text.chars().filter(|c| *c != ' ').count() as u32;
        self.count(run.owner, run.kind, run.layer, n);
        self.text_runs.push(run);
    }

    /// Adds a polyline as a wire with corners rounded to `radius`. `style` supplies width,
    /// layer, kind, accent, id, owner and the pattern flags of `shape` (`seg::DASHED`, ...).
    pub fn push_wire(&mut self, pts: &[(f32, f32)], radius: f32, style: EdgeInst) {
        let flags = style.shape & !seg::MASK;
        for s in round_corners(pts, radius) {
            self.push_edge(EdgeInst {
                p: s.p,
                shape: s.shape | flags,
                dist: s.dist,
                ctr: s.ctr,
                ..style
            });
        }
    }

    /// Sorts every array by layer (back to front) and computes per-layer ranges. Must be called
    /// once after building.
    pub fn finish(&mut self) {
        self.rects.sort_by(|a, b| a.layer.total_cmp(&b.layer));
        self.edges.sort_by(|a, b| a.layer.total_cmp(&b.layer));
        self.text_runs.sort_by_key(|t| t.layer);
        // instances may sit above the deepest module (ports of a module without children)
        self.max_layer = self
            .modules
            .iter()
            .map(|m| m.layer)
            .chain(self.rects.iter().map(|r| r.layer as u32))
            .chain(self.edges.iter().map(|r| r.layer as u32))
            .chain(self.text_runs.iter().map(|r| r.layer))
            .max()
            .unwrap_or(0);
        let n = self.max_layer as usize + 1;
        self.layers = LayerRanges {
            rects: ranges(&self.rects.iter().map(|r| r.layer).collect::<Vec<_>>(), n),
            edges: ranges(&self.edges.iter().map(|r| r.layer).collect::<Vec<_>>(), n),
            texts: ranges(
                &self
                    .text_runs
                    .iter()
                    .map(|r| r.layer as f32)
                    .collect::<Vec<_>>(),
                n,
            ),
        };
        self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    /// Index of the real root module (child of the synthetic top).
    pub fn root(&self) -> usize {
        1
    }

    /// Module index for a pick id (the owning module for ports/edges).
    pub fn module_of(&self, id: Id) -> Option<usize> {
        self.items
            .get(id.0 as usize)
            .filter(|_| id.0 != 0)
            .map(|i| i.module)
    }

    pub fn item(&self, id: Id) -> Option<&Item> {
        self.items.get(id.0 as usize).filter(|_| id.0 != 0)
    }

    /// Total instance count (rects + edge segments + characters of text).
    pub fn instance_count(&self) -> usize {
        self.rects.len()
            + self.edges.len()
            + self
                .text_runs
                .iter()
                .map(|t| t.text.chars().filter(|c| *c != ' ').count())
                .sum::<usize>()
    }

    /// Ids (ascending) of the ports, bundle connectors and wires touched by the world rectangle
    /// `r` (`[x, y, w, h]`, negative sizes allowed), for rubber-band selection. Boxes, tags'
    /// owners and the focus frame are not reported, except a boundary tag, which is its port.
    pub fn ids_in_rect(&self, r: [f32; 4]) -> Vec<Id> {
        let (x0, x1) = (r[0].min(r[0] + r[2]), r[0].max(r[0] + r[2]));
        let (y0, y1) = (r[1].min(r[1] + r[3]), r[1].max(r[1] + r[3]));
        let hit = |a: f32, b: f32, c: f32, d: f32| a <= x1 && c >= x0 && b <= y1 && d >= y0;
        let mut out = std::collections::BTreeSet::new();
        let selectable = |id: u32| {
            self.items
                .get(id as usize)
                .is_some_and(|i| id != 0 && i.kind != ItemKind::Module)
        };
        for q in &self.rects {
            let [x, y, w, h] = q.rect;
            if matches!(
                q.style,
                style::PORT | style::SOCKET | style::ROW | style::TAG
            ) && selectable(q.id)
                && hit(x, y, x + w, y + h)
            {
                out.insert(Id(q.id));
            }
        }
        for e in &self.edges {
            let [a, b, c, d] = e.p;
            if selectable(e.id)
                && matches!(
                    self.items[e.id as usize].kind,
                    ItemKind::Edge | ItemKind::BundleEdge
                )
                && hit(a.min(c), b.min(d), a.max(c), b.max(d))
            {
                out.insert(Id(e.id));
            }
        }
        out.into_iter().collect()
    }

    /// World bounding rect `[x, y, w, h]` of the instances of `ids` (rects and wires; a module
    /// without a rect of its own counts with its node rect). `None` if nothing of them is here.
    /// Handy for [`crate::Camera::frame_rect`].
    pub fn bounds_of(&self, ids: &std::collections::HashSet<Id>) -> Option<[f32; 4]> {
        let mut b: Option<[f32; 4]> = None;
        let mut add = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let c = b.get_or_insert([x0, y0, x1, y1]);
            *c = [c[0].min(x0), c[1].min(y0), c[2].max(x1), c[3].max(y1)];
        };
        let has = |id: u32| id != 0 && ids.contains(&Id(id));
        for r in self.rects.iter().filter(|r| has(r.id)) {
            let [x, y, w, h] = r.rect;
            add(x, y, x + w, y + h);
        }
        for e in self.edges.iter().filter(|e| has(e.id)) {
            let [a, c, d, f] = e.p;
            add(a.min(d), c.min(f), a.max(d), c.max(f));
        }
        for m in self.modules.iter().filter(|m| has(m.id.0)) {
            let [x, y, w, h] = m.rect;
            add(x, y, x + w, y + h);
        }
        b.map(|c| [c[0], c[1], c[2] - c[0], c[3] - c[1]])
    }

    /// Chain of module indices from the root down to `m` (inclusive).
    pub fn path_to(&self, m: usize) -> Vec<usize> {
        let mut v = vec![m];
        let mut cur = m;
        while let Some(p) = self.modules[cur].parent {
            if p == 0 {
                break;
            }
            v.push(p);
            cur = p;
        }
        v.reverse();
        v
    }
}

struct Piece {
    p: [f32; 4],
    shape: u32,
    dist: f32,
    ctr: [f32; 2],
}

/// Splits an orthogonal (or arbitrary) polyline into straight pieces and quarter arcs.
fn round_corners(pts: &[(f32, f32)], radius: f32) -> Vec<Piece> {
    let mut p: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
    for &q in pts {
        if p.last()
            .is_some_and(|l| (l.0 - q.0).abs() + (l.1 - q.1).abs() < 1e-3)
        {
            continue;
        }
        // merge collinear runs
        if p.len() >= 2 {
            let (a, b) = (p[p.len() - 2], p[p.len() - 1]);
            let cross = (b.0 - a.0) * (q.1 - a.1) - (b.1 - a.1) * (q.0 - a.0);
            let dot = (b.0 - a.0) * (q.0 - b.0) + (b.1 - a.1) * (q.1 - b.1);
            if cross.abs() < 1e-3 && dot > 0.0 {
                p.pop();
            }
        }
        p.push(q);
    }
    let n = p.len();
    if n < 2 {
        return Vec::new();
    }
    let len = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    // radius at each interior vertex (only right angles are rounded)
    let mut r = vec![0.0f32; n];
    for i in 1..n - 1 {
        let (a, b, c) = (p[i - 1], p[i], p[i + 1]);
        let (l1, l2) = (len(a, b), len(b, c));
        let dot = (b.0 - a.0) * (c.0 - b.0) + (b.1 - a.1) * (c.1 - b.1);
        if dot.abs() < 1e-3 * l1 * l2 {
            let h1 = if i == 1 { l1 } else { l1 * 0.5 };
            let h2 = if i == n - 2 { l2 } else { l2 * 0.5 };
            r[i] = radius.min(h1).min(h2);
        }
    }
    let mut out = Vec::new();
    let mut dist = 0.0;
    let mut cur = p[0];
    for i in 1..n {
        let (a, b) = (p[i - 1], p[i]);
        let l = len(a, b);
        let u = ((b.0 - a.0) / l, (b.1 - a.1) / l);
        let end = (b.0 - u.0 * r[i], b.1 - u.1 * r[i]);
        let straight = len(cur, end);
        if straight > 1e-3 {
            // wire ends and non-rounded joints keep round caps
            let round = r[i - 1] == 0.0 && r[i] == 0.0;
            out.push(Piece {
                p: [cur.0, cur.1, end.0, end.1],
                shape: if round { seg::CAPSULE } else { seg::BUTT },
                dist,
                ctr: [0.0; 2],
            });
            dist += straight;
        }
        if r[i] > 1e-3 {
            let c = p[i + 1];
            let l2 = len(b, c);
            let v = ((c.0 - b.0) / l2, (c.1 - b.1) / l2);
            let next = (b.0 + v.0 * r[i], b.1 + v.1 * r[i]);
            out.push(Piece {
                p: [end.0, end.1, next.0, next.1],
                shape: seg::ARC,
                dist,
                ctr: [end.0 + v.0 * r[i], end.1 + v.1 * r[i]],
            });
            dist += r[i] * std::f32::consts::FRAC_PI_2;
            cur = next;
        } else {
            cur = b;
        }
    }
    out
}

/// `layers` must be non-decreasing; returns the index range for each layer value `0..n`.
pub(crate) fn ranges(layers: &[f32], n: usize) -> Vec<Range<u32>> {
    let mut out = vec![0..0; n];
    let mut i = 0usize;
    while i < layers.len() {
        let l = layers[i] as usize;
        let start = i;
        while i < layers.len() && layers[i] as usize == l {
            i += 1;
        }
        if l < n {
            out[l] = start as u32..i as u32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_layouts_are_gpu_friendly() {
        assert_eq!(std::mem::size_of::<RectInst>(), 48);
        assert_eq!(std::mem::size_of::<EdgeInst>(), 56);
        let r = RectInst {
            rect: [1.0, 2.0, 3.0, 4.0],
            radius: 5.0,
            layer: 6.0,
            kind: 7.0,
            accent: 8.0,
            id: 9,
            owner: 10,
            style: 11,
            param: 12.0,
        };
        let b = bytemuck::bytes_of(&r);
        assert_eq!(&b[0..4], &1.0f32.to_ne_bytes());
        assert_eq!(&b[16..20], &5.0f32.to_ne_bytes());
        assert_eq!(&b[32..36], &9u32.to_ne_bytes());
        assert_eq!(&b[44..48], &12.0f32.to_ne_bytes());
    }

    fn tiny() -> Scene {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 100.0, 100.0]);
        let root = s.add_module("root", Some(top), 1, [0.0, 0.0, 100.0, 100.0]);
        let a = s.add_module("a", Some(root), 2, [10.0, 10.0, 30.0, 30.0]);
        for (layer, owner) in [(2.0, root), (1.0, top), (2.0, root)] {
            let _ = a;
            s.push_rect(RectInst {
                layer,
                kind: kind::BOX as f32,
                owner: owner as u32,
                id: 1,
                ..Default::default()
            });
        }
        s.push_edge(EdgeInst {
            layer: 2.0,
            kind: kind::SIGNAL_EDGE as f32,
            owner: root as u32,
            ..Default::default()
        });
        s.push_text(TextRun {
            text: "AB C".into(),
            layer: 2,
            owner: root as u32,
            ..Default::default()
        });
        s.finish();
        s
    }

    #[test]
    fn finish_sorts_by_layer_and_builds_ranges() {
        let s = tiny();
        assert!(s.rects.windows(2).all(|w| w[0].layer <= w[1].layer));
        assert_eq!(s.layers.rects.len(), 3);
        assert_eq!(s.layers.rects[1], 0..1);
        assert_eq!(s.layers.rects[2], 1..3);
        assert_eq!(s.layers.rects[0], 0..0);
        assert_eq!(s.layers.edges[2], 0..1);
        assert_eq!(s.layers.texts[2], 0..1);
        assert_eq!(s.modules[1].counts[kind::BOX as usize], 2);
        assert_eq!(s.modules[1].counts[kind::NAME_TEXT as usize], 3);
        assert_eq!(s.modules[1].layer_mask, 0b100);
        assert_eq!(s.instance_count(), 3 + 1 + 3);
    }

    #[test]
    fn ids_keys_and_paths() {
        let mut s = tiny();
        let a = s.modules[2].id;
        assert_eq!(s.module_of(a), Some(2));
        assert_eq!(s.module_of(Id(0)), None);
        assert_eq!(s.path_to(2), vec![1, 2]);
        assert_ne!(s.generation, 0);
        assert_ne!(s.key_of(a.0), s.key_of(a.0 + 1));
        s.set_key(a, 77);
        assert_eq!(s.key_of(a.0), 77);
    }

    #[test]
    fn instances_above_the_deepest_module_are_drawn() {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 10.0, 10.0]);
        let leaf = s.add_module("leaf", Some(top), 1, [0.0, 0.0, 10.0, 10.0]);
        s.push_rect(RectInst {
            layer: 2.0,
            owner: leaf as u32,
            ..Default::default()
        });
        s.finish();
        assert_eq!(s.max_layer, 2);
        assert_eq!(s.layers.rects[2], 0..1);
    }

    #[test]
    fn rubber_band_finds_ports_and_wires_not_boxes() {
        let mut s = tiny();
        let port = s.new_item(ItemKind::Port, "p", 1);
        let wire = s.new_item(ItemKind::Edge, "w", 1);
        s.push_rect(RectInst {
            rect: [200.0, 200.0, 8.0, 8.0],
            style: style::PORT,
            id: port.0,
            owner: 1,
            ..Default::default()
        });
        s.push_rect(RectInst {
            rect: [190.0, 190.0, 80.0, 80.0],
            style: style::CARD,
            id: s.modules[2].id.0,
            owner: 1,
            ..Default::default()
        });
        s.push_edge(EdgeInst {
            p: [204.0, 204.0, 300.0, 204.0],
            id: wire.0,
            owner: 1,
            ..Default::default()
        });
        assert_eq!(s.ids_in_rect([195.0, 195.0, 20.0, 20.0]), vec![port, wire]);
        // dragged up-left, only the wire
        assert_eq!(s.ids_in_rect([290.0, 220.0, -20.0, -40.0]), vec![wire]);
        assert!(s.ids_in_rect([500.0, 500.0, 5.0, 5.0]).is_empty());
    }

    #[test]
    fn bounds_of_covers_rects_wires_and_bare_modules() {
        let mut s = tiny();
        let wire = s.new_item(ItemKind::Edge, "w", 1);
        s.push_edge(EdgeInst {
            p: [204.0, 50.0, 150.0, 90.0],
            id: wire.0,
            owner: 1,
            ..Default::default()
        });
        let a = s.modules[2].id;
        let ids = [wire, a].into_iter().collect();
        assert_eq!(s.bounds_of(&ids), Some([10.0, 10.0, 194.0, 80.0]));
        assert_eq!(s.bounds_of(&Default::default()), None);
    }

    #[test]
    fn long_text_is_ellipsized_into_its_width() {
        let mut s = tiny();
        s.push_text(TextRun {
            text: "a_very_long_signal_name_indeed".into(),
            max_w: 50.0,
            owner: 1,
            layer: 2,
            ..Default::default()
        });
        let t = s.text_runs.last().unwrap();
        assert!(t.text.ends_with(text::ELLIPSIS));
        assert!(t.bounds()[2] <= 50.1);
    }

    #[test]
    fn wires_get_rounded_corners_without_gaps() {
        let mut s = tiny();
        s.edges.clear();
        let pts = [(0.0, 0.0), (50.0, 0.0), (50.0, 40.0), (90.0, 40.0)];
        s.push_wire(
            &pts,
            10.0,
            EdgeInst {
                owner: 1,
                kind: kind::SIGNAL_EDGE as f32,
                width: 2.0,
                ..Default::default()
            },
        );
        assert_eq!(s.edges.len(), 5, "3 straights + 2 arcs");
        for w in s.edges.windows(2) {
            assert!((w[0].p[2] - w[1].p[0]).abs() < 1e-3 && (w[0].p[3] - w[1].p[1]).abs() < 1e-3);
            assert!(w[1].dist > w[0].dist);
        }
        for a in s.edges.iter().filter(|e| e.shape == seg::ARC) {
            for q in [(a.p[0], a.p[1]), (a.p[2], a.p[3])] {
                let r = ((q.0 - a.ctr[0]).powi(2) + (q.1 - a.ctr[1]).powi(2)).sqrt();
                assert!((r - 10.0).abs() < 1e-3);
            }
        }
        assert_eq!((s.edges[0].p[0], s.edges[0].p[1]), pts[0]);
        assert_eq!((s.edges[4].p[2], s.edges[4].p[3]), pts[3]);
        // a straight two-point wire stays one capsule
        s.edges.clear();
        s.push_wire(
            &[(0.0, 0.0), (5.0, 0.0), (9.0, 0.0)],
            10.0,
            EdgeInst {
                owner: 1,
                kind: kind::SIGNAL_EDGE as f32,
                ..Default::default()
            },
        );
        assert_eq!(s.edges.len(), 1);
        assert_eq!(s.edges[0].shape, seg::CAPSULE);
    }
}
