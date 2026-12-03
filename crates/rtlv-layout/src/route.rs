//! Manual arrangement (ADR-0008): nodes pinned at user positions on top of an automatic layout,
//! with the affected wires rerouted orthogonally around the boxes. Everything else keeps its
//! automatic route.
//!
//! The router is a bounded candidate search (straight / one vertical run / over-or-under
//! detour), fast enough to run on every frame of a drag. It avoids boxes as far as such routes
//! allow; where boxes overlap or enclose a port, a wire may cross one.

use std::collections::{HashMap, HashSet};

use crate::{LayoutInput, NodeId, Placed, Point, PortId, Rect, self_loop_route, simplify};

#[derive(Clone, Debug, PartialEq)]
pub struct RouteOptions {
    /// Clearance kept around boxes; also the shortest lead out of / into a port.
    pub margin: f32,
    /// Preferred spacing between parallel runs of different wires.
    pub track: f32,
    /// Search all detours when the nearby ones cross a box. Turn off for frames of a drag in
    /// crowded drawings.
    pub thorough: bool,
}

impl Default for RouteOptions {
    fn default() -> Self {
        RouteOptions {
            margin: 10.0,
            track: 11.0,
            thorough: true,
        }
    }
}

const BEND: f32 = 30.0;
const HIT: f32 = 100_000.0;
const SHARE: f32 = 80.0;
const EPS: f32 = 0.01;
/// Above this many boxes only those near a wire are considered.
const ALL_BOXES: usize = 300;
const REGION: f32 = 500.0;

type PortKey = (NodeId, PortId);

/// Runs already used by other wires, bucketed by their fixed coordinate.
struct Taken {
    track: f32,
    runs: HashMap<(bool, i32), Vec<TakenRun>>,
}

#[derive(Clone, Copy)]
struct TakenRun {
    at: f32,
    lo: f32,
    hi: f32,
    from: PortKey,
    to: PortKey,
}

impl Taken {
    fn add(&mut self, pts: &[Point], from: PortKey, to: PortKey) {
        for s in pts.windows(2) {
            let vertical = (s[0].0 - s[1].0).abs() < EPS;
            let (at, a, b) = if vertical {
                (s[0].0, s[0].1, s[1].1)
            } else {
                (s[0].1, s[0].0, s[1].0)
            };
            let bucket = (at / self.track).floor() as i32;
            self.runs
                .entry((vertical, bucket))
                .or_default()
                .push(TakenRun {
                    at,
                    lo: a.min(b),
                    hi: a.max(b),
                    from,
                    to,
                });
        }
    }

    /// Penalty for running on top of (or hugging) wires of other ports.
    fn cost(&self, vertical: bool, at: f32, a: f32, b: f32, from: PortKey, to: PortKey) -> f32 {
        let (lo, hi) = (a.min(b), a.max(b));
        let bucket = (at / self.track).floor() as i32;
        let mut c = 0.0;
        for k in bucket - 1..=bucket + 1 {
            let Some(v) = self.runs.get(&(vertical, k)) else {
                continue;
            };
            for r in v {
                let near = (r.at - at).abs();
                if near >= self.track * 0.8 || r.from == from || r.to == to {
                    continue;
                }
                let over = hi.min(r.hi) - lo.max(r.lo);
                if over > 1.0 {
                    c += (SHARE + over) * (1.0 - near / self.track);
                }
            }
        }
        c
    }
}

/// A candidate position of a vertical run next to a port: the cost of the stub leading to it and
/// the boxes it could pass through.
struct Column {
    x: f32,
    stub: f32,
    boxes: Vec<usize>,
}

struct Search<'a> {
    boxes: &'a [Rect],
    near: Vec<usize>,
    m: f32,
    thorough: bool,
    taken: &'a Taken,
    from: PortKey,
    to: PortKey,
    /// Box indices of the source and target node.
    u: usize,
    v: usize,
}

impl Search<'_> {
    /// Number of boxes (grown by the margin) the segment passes through.
    fn hits(&self, a: Point, b: Point, skip: Option<usize>) -> u32 {
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        let m = self.m;
        let mut n = 0;
        for &i in &self.near {
            if Some(i) == skip {
                continue;
            }
            let r = &self.boxes[i];
            if x1 > r.x - m + EPS
                && x0 < r.x + r.w + m - EPS
                && y1 > r.y - m + EPS
                && y0 < r.y + r.h + m - EPS
            {
                n += 1;
            }
        }
        n
    }

    /// [`Search::seg`] for a horizontal run at `y`, given the boxes reaching that level.
    fn level(&self, boxes: &[usize], x1: f32, x2: f32, y: f32) -> f32 {
        let (lo, hi) = (x1.min(x2), x1.max(x2));
        if hi - lo < EPS {
            return 0.0;
        }
        let m = self.m;
        let hits = boxes
            .iter()
            .filter(|&&i| {
                let r = &self.boxes[i];
                hi > r.x - m + EPS && lo < r.x + r.w + m - EPS
            })
            .count();
        let shared = self.taken.cost(false, y, lo, hi, self.from, self.to);
        hi - lo + shared + HIT * hits as f32
    }

    fn column(&self, x: f32, stub: f32) -> Column {
        let m = self.m;
        let boxes = self
            .near
            .iter()
            .copied()
            .filter(|&i| {
                let r = &self.boxes[i];
                x > r.x - m + EPS && x < r.x + r.w + m - EPS
            })
            .collect();
        Column { x, stub, boxes }
    }

    /// [`Search::seg`] for a vertical run in column `c`.
    fn vertical(&self, c: &Column, y1: f32, y2: f32) -> f32 {
        let (lo, hi) = (y1.min(y2), y1.max(y2));
        if hi - lo < EPS {
            return 0.0;
        }
        let m = self.m;
        let hits = c
            .boxes
            .iter()
            .filter(|&&i| {
                let r = &self.boxes[i];
                hi > r.y - m + EPS && lo < r.y + r.h + m - EPS
            })
            .count();
        let shared = self.taken.cost(true, c.x, lo, hi, self.from, self.to);
        hi - lo + shared + HIT * hits as f32
    }

    fn seg(&self, a: Point, b: Point, skip: Option<usize>) -> f32 {
        let len = (a.0 - b.0).abs() + (a.1 - b.1).abs();
        if len < EPS {
            return 0.0;
        }
        let vertical = (a.0 - b.0).abs() < EPS;
        let shared = if vertical {
            self.taken.cost(true, a.0, a.1, b.1, self.from, self.to)
        } else {
            self.taken.cost(false, a.1, a.0, b.0, self.from, self.to)
        };
        len + shared + HIT * self.hits(a, b, skip) as f32
    }
}

fn push_unique(v: &mut Vec<f32>, x: f32) {
    if x.is_finite() && !v.iter().any(|y| (y - x).abs() < 0.5) {
        v.push(x);
    }
}

/// The `n` values closest to `to`.
fn closest(mut v: Vec<f32>, to: impl Fn(f32) -> f32, n: usize) -> Vec<f32> {
    v.sort_by(|a, b| to(*a).total_cmp(&to(*b)).then(a.total_cmp(b)));
    v.truncate(n);
    v
}

/// Orthogonal route from `s` (leaving rightwards) to `t` (entering rightwards). `lead` is the
/// run preferred before the first and after the last bend (room for a wire label).
fn route(q: &Search, s: Point, t: Point, lead: (f32, f32), track: f32) -> Vec<Point> {
    let m = q.m;
    let short = |x1: f32, x2: f32| {
        // missing label room is a mild cost, never worth crossing a box
        0.5 * ((lead.0 - (x1 - s.0)).max(0.0) + (lead.1 - (t.0 - x2)).max(0.0))
    };
    let mut best: (f32, Vec<Point>) = (f32::MAX, Vec::new());
    if (s.1 - t.1).abs() < 1e-3 && t.0 > s.0 {
        let end = (t.0, s.1);
        let hit = q.hits(s, end, Some(q.u)) > 0 && q.hits(s, end, Some(q.v)) > 0;
        let others = q.near.iter().any(|&i| {
            let r = &q.boxes[i];
            i != q.u
                && i != q.v
                && t.0 > r.x
                && s.0 < r.x + r.w
                && s.1 > r.y - m + EPS
                && s.1 < r.y + r.h + m - EPS
        });
        if !hit && !others {
            return vec![s, end];
        }
    }

    // candidate coordinates of the vertical runs and of the detour level
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for base in [
        s.0 + m,
        s.0 + lead.0.max(m),
        t.0 - m,
        t.0 - lead.1.max(m),
        (s.0 + t.0) * 0.5,
    ] {
        for k in [0.0, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0] {
            push_unique(&mut xs, base + k * track);
        }
    }
    for &i in &q.near {
        let r = &q.boxes[i];
        for k in 0..4 {
            let off = m + k as f32 * track;
            push_unique(&mut xs, r.x - off);
            push_unique(&mut xs, r.x + r.w + off);
            push_unique(&mut ys, r.y - off);
            push_unique(&mut ys, r.y + r.h + off);
        }
    }
    push_unique(&mut ys, (s.1 + t.1) * 0.5);

    // one vertical run
    let z: Vec<f32> = xs
        .iter()
        .copied()
        .filter(|&x| x >= s.0 + m - EPS && x <= t.0 - m + EPS)
        .collect();
    for x in z {
        let (a, b) = ((x, s.1), (x, t.1));
        let cost = q.seg(s, a, Some(q.u))
            + q.seg(a, b, None)
            + q.seg(b, t, Some(q.v))
            + 2.0 * BEND
            + short(x, x);
        if cost < best.0 {
            best = (cost, vec![s, a, b, t]);
        }
    }

    // over / under: needed when going backwards or when a box is in the way. The nearby
    // candidates first; only if all of them cross a box, a wider search for a clean one
    let (nx, ny) = if q.thorough { (24, 48) } else { (14, 28) };
    for (wide, nx, ny) in [(false, nx, ny), (true, 64, 240)] {
        if best.0 < HIT || (wide && !q.thorough) {
            break;
        }
        // the wider pass is only after routes crossing nothing, which prunes it hard
        let mut bound = if wide { HIT } else { best.0 };
        let x1s = closest(
            xs.iter().copied().filter(|&x| x >= s.0 + m - EPS).collect(),
            |x| (x - s.0 - lead.0.max(m)).abs(),
            nx,
        );
        let x2s = closest(
            xs.iter().copied().filter(|&x| x <= t.0 - m + EPS).collect(),
            |x| (t.0 - lead.1.max(m) - x).abs(),
            nx,
        );
        // the stubs at the two ports do not depend on the level
        let x1s: Vec<Column> = x1s
            .into_iter()
            .map(|x| q.column(x, q.seg(s, (x, s.1), Some(q.u))))
            .filter(|c| c.stub < bound)
            .collect();
        let x2s: Vec<Column> = x2s
            .into_iter()
            .map(|x| q.column(x, q.seg((x, t.1), t, Some(q.v))))
            .filter(|c| c.stub < bound)
            .collect();
        if x1s.is_empty() || x2s.is_empty() {
            continue;
        }
        let levels = closest(ys.clone(), |y| (y - s.1).abs() + (y - t.1).abs(), ny);
        let mut first = Vec::with_capacity(x1s.len());
        let mut last = Vec::with_capacity(x2s.len());
        for yc in levels {
            // levels come nearest first: no farther one can still win
            if (yc - s.1).abs() + (yc - t.1).abs() + (t.0 - s.0).abs() + 4.0 * BEND >= bound {
                break;
            }
            first.clear();
            first.extend(
                x1s.iter()
                    .map(|c| (c.x, c.stub + q.vertical(c, s.1, yc)))
                    .filter(|c| c.1 + 4.0 * BEND < bound),
            );
            if first.is_empty() {
                continue;
            }
            last.clear();
            last.extend(
                x2s.iter()
                    .map(|c| (c.x, c.stub + q.vertical(c, yc, t.1)))
                    .filter(|c| c.1 + 4.0 * BEND < bound),
            );
            if last.is_empty() {
                continue;
            }
            // boxes the level run could pass through
            let level: Vec<usize> = q
                .near
                .iter()
                .copied()
                .filter(|&i| {
                    let r = &q.boxes[i];
                    yc > r.y - m + EPS && yc < r.y + r.h + m - EPS
                })
                .collect();
            for &(x1, c1) in &first {
                if c1 + 4.0 * BEND >= bound {
                    continue;
                }
                for &(x2, c2) in &last {
                    let partial = c1 + c2 + 4.0 * BEND + short(x1, x2) + (x2 - x1).abs();
                    if partial >= bound {
                        continue;
                    }
                    let cost = partial - (x2 - x1).abs() + q.level(&level, x1, x2, yc);
                    if cost < bound {
                        bound = cost;
                        best = (cost, vec![s, (x1, s.1), (x1, yc), (x2, yc), (x2, t.1), t]);
                    }
                }
            }
        }
    }
    if best.1.is_empty() {
        let x = s.0 + m;
        best.1 = vec![s, (x, s.1), (x, t.1), t];
    }
    simplify(best.1)
}

/// True if the polyline passes through the interior of `r`.
fn crosses(pts: &[Point], r: &Rect) -> bool {
    pts.windows(2).any(|s| {
        let (x0, x1) = (s[0].0.min(s[1].0), s[0].0.max(s[1].0));
        let (y0, y1) = (s[0].1.min(s[1].1), s[0].1.max(s[1].1));
        x1 > r.x + EPS && x0 < r.x + r.w - EPS && y1 > r.y + EPS && y0 < r.y + r.h - EPS
    })
}

/// `placed` (the automatic layout of `input`) with the nodes of `fixed` moved so that their
/// top-left corner is at the given point. Ports move with their node. Wires attached to a moved
/// node, and wires a moved node now covers, are rerouted around the boxes; all others keep their
/// route. Unknown node ids and non-finite positions are ignored; a position equal to the
/// automatic one changes nothing. A pure function of its arguments.
pub fn arrange(
    input: &LayoutInput,
    placed: &Placed,
    fixed: &[(NodeId, Point)],
    opts: &RouteOptions,
) -> Placed {
    let mut out = placed.clone();
    let index: HashMap<NodeId, usize> = out
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id, i))
        .collect();
    let mut delta: HashMap<NodeId, Point> = HashMap::new();
    for &(id, p) in fixed {
        let Some(&i) = index.get(&id) else { continue };
        if !p.0.is_finite() || !p.1.is_finite() {
            continue;
        }
        let r = &mut out.nodes[i].rect;
        let d = (p.0 - placed.nodes[i].rect.x, p.1 - placed.nodes[i].rect.y);
        r.x = p.0;
        r.y = p.1;
        if d.0.abs() > 1e-3 || d.1.abs() > 1e-3 {
            delta.insert(id, d);
        } else {
            delta.remove(&id);
        }
    }
    if delta.is_empty() {
        return out;
    }
    let mut ports: HashMap<(NodeId, PortId, bool), Point> = HashMap::new();
    for p in &mut out.ports {
        let r = out.nodes[index[&p.node]].rect;
        if let Some(d) = delta.get(&p.node) {
            // keep ports exactly on the box edge
            p.x = if p.is_input { r.x } else { r.x + r.w };
            p.y += d.1;
        }
        ports.insert((p.node, p.port, p.is_input), (p.x, p.y));
    }
    let boxes: Vec<Rect> = out.nodes.iter().map(|n| n.rect).collect();
    let moved: Vec<Rect> = out
        .nodes
        .iter()
        .filter(|n| delta.contains_key(&n.id))
        .map(|n| n.rect)
        .collect();
    let ends: HashMap<u32, (PortKey, PortKey)> =
        input.edges.iter().map(|e| (e.id, (e.from, e.to))).collect();
    let lead: HashMap<NodeId, (f32, f32)> = input
        .nodes
        .iter()
        .map(|n| (n.id, (n.label_gap, n.label_gap_in)))
        .collect();

    let mut taken = Taken {
        track: opts.track.max(1.0),
        runs: HashMap::new(),
    };
    let mut redo: HashSet<usize> = HashSet::new();
    for (k, e) in out.edges.iter().enumerate() {
        let Some(&(from, to)) = ends.get(&e.id) else {
            continue;
        };
        if delta.contains_key(&from.0)
            || delta.contains_key(&to.0)
            || moved.iter().any(|r| crosses(&e.points, r))
        {
            redo.insert(k);
        } else {
            taken.add(&e.points, from, to);
        }
    }
    let mut order: Vec<usize> = redo.into_iter().collect();
    order.sort_unstable();
    let mut loops: HashMap<NodeId, usize> = HashMap::new();
    for k in order {
        let (from, to) = ends[&out.edges[k].id];
        let (Some(&s), Some(&t)) = (
            ports.get(&(from.0, from.1, false)),
            ports.get(&(to.0, to.1, true)),
        ) else {
            continue;
        };
        let (u, v) = (index[&from.0], index[&to.0]);
        let pts = if u == v {
            let r = boxes[u];
            let rank = loops.entry(from.0).or_default();
            *rank += 1;
            self_loop_route(r.x, r.y, r.w, s.1 - r.y, t.1 - r.y, *rank - 1)
        } else {
            let near: Vec<usize> = if boxes.len() <= ALL_BOXES {
                (0..boxes.len()).collect()
            } else {
                let (x0, x1) = (s.0.min(t.0) - REGION, s.0.max(t.0) + REGION);
                let (y0, y1) = (s.1.min(t.1) - REGION, s.1.max(t.1) + REGION);
                (0..boxes.len())
                    .filter(|&i| {
                        let r = &boxes[i];
                        r.x <= x1 && r.x + r.w >= x0 && r.y <= y1 && r.y + r.h >= y0
                    })
                    .collect()
            };
            let q = Search {
                boxes: &boxes,
                near,
                m: opts.margin,
                thorough: opts.thorough,
                taken: &taken,
                from,
                to,
                u,
                v,
            };
            let want = (
                lead.get(&from.0).map_or(0.0, |l| l.0),
                lead.get(&to.0).map_or(0.0, |l| l.1),
            );
            route(&q, s, t, want, taken.track)
        };
        taken.add(&pts, from, to);
        out.edges[k].points = pts;
    }

    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let corners = boxes
        .iter()
        .flat_map(|r| [(r.x, r.y), (r.x + r.w, r.y + r.h)]);
    for p in corners.chain(out.edges.iter().flat_map(|e| e.points.iter().copied())) {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    if !boxes.is_empty() {
        out.bounds = Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
    }
    out
}
