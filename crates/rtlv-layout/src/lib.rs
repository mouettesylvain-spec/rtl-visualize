//! Pure, deterministic layered (Sugiyama-style) layout with orthogonal edge routing.
//!
//! Direction is fixed left -> right: input ports on a node's left side, output ports on its
//! right side. Boundary ports of the module are modelled by the caller as pseudo-nodes with
//! [`NodeKind::BoundaryIn`] / [`NodeKind::BoundaryOut`]; they are forced to the first / last column.
//!
//! Invalid edges (unknown node or port) are skipped and listed in [`Placed::skipped_edges`].

#![allow(clippy::needless_range_loop)]

mod cache;
mod cluster;
mod grid;
mod hint;
mod route;
mod sugiyama;

pub use cache::{LayoutCache, layout_cached};
pub use cluster::{Cluster, ClusteredLayout, layout_clustered};
pub use hint::{NodeOrder, OrderHint, SLACK_DIV, SLACK_MIN};
pub use route::{RouteOptions, arrange};

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

pub type NodeId = u32;
pub type PortId = u32;
pub type EdgeId = u32;
pub type Point = (f32, f32);

#[derive(Clone, Debug, PartialEq)]
pub struct PortSpec {
    pub id: PortId,
    /// Ports are placed top to bottom sorted by `(order_hint, id)`.
    pub order_hint: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NodeKind {
    #[default]
    Normal,
    /// Module input boundary pseudo-node (placed in the first column).
    BoundaryIn,
    /// Module output boundary pseudo-node (placed in the last column).
    BoundaryOut,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeSpec {
    pub id: NodeId,
    pub w: f32,
    pub h: f32,
    pub in_ports: Vec<PortSpec>,
    pub out_ports: Vec<PortSpec>,
    pub kind: NodeKind,
    /// Explicit port positions `(port, is_input, y offset from the node top)`, for nodes with
    /// headers or fixed rows. Ports not listed are spaced evenly.
    pub port_y: Vec<(PortId, bool, f32)>,
    /// Free horizontal space to keep right of this node's column, before the first routing
    /// track (room for labels on the outgoing wires).
    pub label_gap: f32,
    /// Same on the left of this node's column, after the last track (incoming wires).
    pub label_gap_in: f32,
}

impl NodeSpec {
    pub fn new(id: NodeId, w: f32, h: f32) -> Self {
        Self {
            id,
            w,
            h,
            in_ports: vec![],
            out_ports: vec![],
            kind: NodeKind::Normal,
            port_y: vec![],
            label_gap: 0.0,
            label_gap_in: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EdgeSpec {
    pub id: EdgeId,
    /// (node, output port)
    pub from: (NodeId, PortId),
    /// (node, input port)
    pub to: (NodeId, PortId),
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutOptions {
    /// Minimum vertical gap between nodes in a column.
    pub node_gap: f32,
    /// Minimum horizontal gap between columns.
    pub min_layer_gap: f32,
    /// Spacing between parallel routing tracks.
    pub track_spacing: f32,
    /// Gap between packed disconnected components.
    pub component_gap: f32,
    /// Barycenter sweeps (bounded).
    pub crossing_iterations: usize,
    /// Vertical coordinate refinement sweeps (bounded).
    pub y_iterations: usize,
    /// More than this many nodes -> grid packing fallback.
    pub grid_fallback_threshold: usize,
    /// Optional wall-clock budget; exceeding it falls back to grid packing.
    /// (Makes the result time dependent, so leave `None` when determinism matters.)
    pub time_budget: Option<Duration>,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            node_gap: 20.0,
            min_layer_gap: 24.0,
            track_spacing: 8.0,
            component_gap: 40.0,
            crossing_iterations: 12,
            y_iterations: 8,
            grid_fallback_threshold: 2500,
            time_budget: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutInput {
    pub nodes: Vec<NodeSpec>,
    pub edges: Vec<EdgeSpec>,
    pub options: LayoutOptions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedNode {
    pub id: NodeId,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedPort {
    pub node: NodeId,
    pub port: PortId,
    pub is_input: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedEdge {
    pub id: EdgeId,
    /// Orthogonal polyline from the source port to the target port.
    pub points: Vec<Point>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    /// Same order as `LayoutInput::nodes`.
    pub nodes: Vec<PlacedNode>,
    /// Per node (input order): input ports then output ports, each in top-to-bottom order.
    pub ports: Vec<PlacedPort>,
    /// Same order as `LayoutInput::edges`, minus skipped edges.
    pub edges: Vec<PlacedEdge>,
    pub bounds: Rect,
    /// True when grid packing was used (edges may then cross nodes).
    pub fallback: bool,
    pub skipped_edges: Vec<EdgeId>,
}

// ---------------------------------------------------------------- internals

pub(crate) struct REdge {
    pub id: EdgeId,
    pub u: usize,
    pub v: usize,
    pub off_u: f32,
    pub off_v: f32,
    pub weight: f32,
}

pub(crate) struct Model<'a> {
    pub nodes: &'a [NodeSpec],
    /// (port id, y offset from node top), sorted top to bottom.
    pub in_off: Vec<Vec<(PortId, f32)>>,
    pub out_off: Vec<Vec<(PortId, f32)>>,
    pub edges: Vec<REdge>,
    pub skipped: Vec<EdgeId>,
    /// Per node: where the hint had it.
    pub prev: Vec<Option<NodeOrder>>,
    /// Hinted long wires: `(source node, source offset bits, columns right of it) -> y`.
    pub prev_wires: HashMap<(usize, u32, u32), f32>,
}

fn port_offsets(node: &NodeSpec, inputs: bool) -> Vec<(PortId, f32)> {
    let ports = if inputs {
        &node.in_ports
    } else {
        &node.out_ports
    };
    let mut v: Vec<&PortSpec> = ports.iter().collect();
    v.sort_by_key(|p| (p.order_hint, p.id));
    v.dedup_by_key(|p| p.id);
    let n = v.len() as f32;
    v.iter()
        .enumerate()
        .map(|(i, p)| {
            let fixed = node
                .port_y
                .iter()
                .find(|f| f.0 == p.id && f.1 == inputs)
                .map(|f| f.2.clamp(0.0, node.h.max(0.0)));
            (p.id, fixed.unwrap_or(node.h * (i as f32 + 1.0) / (n + 1.0)))
        })
        .collect()
}

impl<'a> Model<'a> {
    fn new(input: &'a LayoutInput) -> Self {
        let nodes = &input.nodes[..];
        let in_off: Vec<_> = nodes.iter().map(|n| port_offsets(n, true)).collect();
        let out_off: Vec<_> = nodes.iter().map(|n| port_offsets(n, false)).collect();
        let mut index: HashMap<NodeId, usize> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            index.entry(n.id).or_insert(i);
        }
        let find = |offs: &[(PortId, f32)], p: PortId| offs.iter().find(|x| x.0 == p).map(|x| x.1);
        let mut edges = Vec::new();
        let mut skipped = Vec::new();
        for e in &input.edges {
            let resolved = (|| {
                let u = *index.get(&e.from.0)?;
                let v = *index.get(&e.to.0)?;
                let off_u = find(&out_off[u], e.from.1)?;
                let off_v = find(&in_off[v], e.to.1)?;
                Some((u, v, off_u, off_v))
            })();
            match resolved {
                Some((u, v, off_u, off_v)) => edges.push(REdge {
                    id: e.id,
                    u,
                    v,
                    off_u,
                    off_v,
                    weight: if e.weight.is_finite() && e.weight > 0.0 {
                        e.weight
                    } else {
                        1.0
                    },
                }),
                None => skipped.push(e.id),
            }
        }
        Model {
            nodes,
            in_off,
            out_off,
            edges,
            skipped,
            prev: vec![None; nodes.len()],
            prev_wires: HashMap::new(),
        }
    }

    fn apply(&mut self, hint: &OrderHint) {
        for (i, n) in self.nodes.iter().enumerate() {
            self.prev[i] = hint.nodes.get(&n.id).copied().filter(|p| p.y.is_finite());
        }
        if self.prev.iter().all(Option::is_none) {
            return;
        }
        for (i, n) in self.nodes.iter().enumerate() {
            let range = (n.id, PortId::MIN, 0)..=(n.id, PortId::MAX, u32::MAX);
            for (&(_, port, k), &y) in hint.wires.range(range) {
                if let Some(&(_, off)) = self.out_off[i].iter().find(|o| o.0 == port)
                    && y.is_finite()
                {
                    self.prev_wires.insert((i, off.to_bits(), k), y);
                }
            }
        }
    }
}

/// Geometry produced by a layout stage. `pos` indexed by node, `routes` by resolved edge.
pub(crate) struct Geometry {
    pub pos: Vec<Point>,
    pub routes: Vec<Vec<Point>>,
    /// What a following layout takes as its hint.
    pub order: OrderHint,
}

/// Remove duplicate points and collinear middle points.
pub(crate) fn simplify(p: Vec<Point>) -> Vec<Point> {
    let mut d: Vec<Point> = Vec::with_capacity(p.len());
    for q in p {
        if d.last() != Some(&q) {
            d.push(q);
        }
    }
    let mut out: Vec<Point> = Vec::with_capacity(d.len());
    for q in d {
        while out.len() >= 2 {
            let a = out[out.len() - 2];
            let b = out[out.len() - 1];
            if (a.0 == b.0 && b.0 == q.0) || (a.1 == b.1 && b.1 == q.1) {
                out.pop();
            } else {
                break;
            }
        }
        out.push(q);
    }
    if out.len() == 1 {
        out.push(out[0]);
    }
    out
}

/// Route of a self loop: out of the right port, over the node top, back into the left port.
pub(crate) fn self_loop_route(
    x: f32,
    y: f32,
    w: f32,
    off_u: f32,
    off_v: f32,
    rank: usize,
) -> Vec<Point> {
    let d = 6.0;
    let top = y - 6.0 - 3.0 * rank as f32;
    simplify(vec![
        (x + w, y + off_u),
        (x + w + d, y + off_u),
        (x + w + d, top),
        (x - d, top),
        (x - d, y + off_v),
        (x, y + off_v),
    ])
}

fn find(parent: &mut [usize], mut a: usize) -> usize {
    while parent[a] != a {
        parent[a] = parent[parent[a]];
        a = parent[a];
    }
    a
}

/// Compute the layout. Deterministic for a given input (when `time_budget` is `None`).
pub fn layout(input: &LayoutInput) -> Placed {
    layout_hinted(input, None).0
}

/// [`layout`] steered by the order of a previous version of the graph, plus the hint describing
/// this result (to pass to the next one). `None`, an empty hint or one naming none of the nodes
/// give exactly the result of [`layout`]; the same input and hint give the same output, and an
/// unchanged input with its own hint reproduces itself.
///
/// Known nodes keep their relative order inside a column unless that costs more than
/// `max(SLACK_MIN, c / SLACK_DIV)` crossings between adjacent columns over the `c` of the order
/// found without it; new nodes go next to their neighbours.
pub fn layout_hinted(input: &LayoutInput, hint: Option<&OrderHint>) -> (Placed, OrderHint) {
    let mut m = Model::new(input);
    if let Some(h) = hint {
        m.apply(h);
    }
    let opts = &input.options;
    let n = m.nodes.len();
    let deadline = opts.time_budget.map(|d| Instant::now() + d);

    let mut fallback = n > opts.grid_fallback_threshold;
    let mut geo = None;
    if !fallback {
        geo = layout_components(&m, opts, deadline);
        fallback = geo.is_none();
    }
    let mut geo = geo.unwrap_or_else(|| grid::layout(&m, opts));
    let order = std::mem::take(&mut geo.order);
    (assemble(&m, geo, fallback), order)
}

fn layout_components(
    m: &Model,
    opts: &LayoutOptions,
    deadline: Option<Instant>,
) -> Option<Geometry> {
    let n = m.nodes.len();
    let mut parent: Vec<usize> = (0..n).collect();
    for e in &m.edges {
        let (a, b) = (find(&mut parent, e.u), find(&mut parent, e.v));
        if a != b {
            parent[a.max(b)] = a.min(b);
        }
    }
    // components in order of their smallest node index
    let mut comp_of = vec![usize::MAX; n];
    let mut comps: Vec<(Vec<usize>, Vec<usize>)> = Vec::new();
    let mut local = vec![0usize; n];
    for i in 0..n {
        let r = find(&mut parent, i);
        if comp_of[r] == usize::MAX {
            comp_of[r] = comps.len();
            comps.push((vec![], vec![]));
        }
        let c = comp_of[r];
        local[i] = comps[c].0.len();
        comps[c].0.push(i);
    }
    for (k, e) in m.edges.iter().enumerate() {
        let r = find(&mut parent, e.u);
        comps[comp_of[r]].1.push(k);
    }

    let mut outs = Vec::with_capacity(comps.len());
    for (nodes, edges) in &comps {
        outs.push(sugiyama::layout_component(
            m, nodes, edges, &local, opts, deadline,
        )?);
    }

    let (offs, shelf) = pack(m, &comps, &outs, opts.component_gap);

    let mut geo = Geometry {
        pos: vec![(0.0, 0.0); n],
        routes: vec![vec![]; m.edges.len()],
        order: OrderHint::default(),
    };
    for (c, (nodes, edges)) in comps.iter().enumerate() {
        let (ox, oy) = offs[c];
        for (i, &g) in nodes.iter().enumerate() {
            let p = outs[c].pos[i];
            geo.pos[g] = (p.0 + ox, p.1 + oy);
            geo.order.nodes.entry(m.nodes[g].id).or_insert(NodeOrder {
                component: c as u32,
                layer: outs[c].layer[i] as u32,
                y: p.1 + oy + m.nodes[g].h * 0.5,
                shelf: shelf[c],
            });
        }
        for &(src, off, k, y) in &outs[c].wires {
            let g = nodes[src];
            if let Some(&(port, _)) = m.out_off[g].iter().find(|o| o.1.to_bits() == off) {
                geo.order.wires.insert((m.nodes[g].id, port, k), y + oy);
            }
        }
        for (i, &k) in edges.iter().enumerate() {
            geo.routes[k] = outs[c].routes[i]
                .iter()
                .map(|p| (p.0 + ox, p.1 + oy))
                .collect();
        }
    }
    Some(geo)
}

#[allow(clippy::too_many_arguments)]
/// Shelf packing of `ids` into rows about `target` wide, from `at`: components the hint knows in
/// their previous reading order and rows, then the others, tallest first. Returns the width used.
fn shelves(
    m: &Model,
    comps: &[Component],
    ids: &[usize],
    outs: &[sugiyama::CompOut],
    gap: f32,
    target: f32,
    at: Point,
    offs: &mut [Point],
    shelf: &mut [Option<(u32, u32)>],
) -> f32 {
    // previous (row, column, y) of every component
    let was: BTreeMap<usize, (u32, u32, f32)> = ids
        .iter()
        .filter_map(|&c| {
            comps[c]
                .0
                .iter()
                .filter_map(|&i| m.prev[i])
                .filter_map(|p| p.shelf.map(|s| (s.0, s.1, p.y)))
                .min_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)))
                .map(|w| (c, w))
        })
        .collect();
    let mut order = ids.to_vec();
    order.sort_by(|a, b| match (was.get(a), was.get(b)) {
        (Some(x), Some(y)) => (x.0, x.1)
            .cmp(&(y.0, y.1))
            .then(x.2.total_cmp(&y.2))
            .then(a.cmp(b)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => outs[*b].h.total_cmp(&outs[*a].h).then(a.cmp(b)),
    });
    let (mut cx, mut cy, mut row_h, mut used) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let (mut row, mut col, mut was_row) = (0u32, 0u32, None);
    for &c in &order {
        let o = &outs[c];
        let wraps = match was.get(&c) {
            // a known row may grow a little before it breaks differently
            Some(w) => was_row.is_some_and(|r| r != w.0) || cx + o.w > target * 1.25,
            None => cx + o.w > target,
        };
        was_row = was.get(&c).map(|w| w.0);
        if cx > 0.0 && wraps {
            cx = 0.0;
            cy += row_h + gap;
            row_h = 0.0;
            row += 1;
            col = 0;
        }
        offs[c] = (at.0 + cx, at.1 + cy);
        shelf[c] = Some((row, col));
        col += 1;
        used = used.max(cx + o.w);
        cx += o.w + gap;
        row_h = row_h.max(o.h);
    }
    used
}

/// `(node indices, edge indices)` of one connected component.
type Component = (Vec<usize>, Vec<usize>);

/// Positions of the connected components (and the shelf slot of the packed ones). Components
/// holding the module boundary stay at the edges of the drawing: the one with the inputs
/// leftmost, the one with the outputs rightmost (or, if one component holds both, it comes first
/// and the others go below it).
fn pack(
    m: &Model,
    comps: &[Component],
    outs: &[sugiyama::CompOut],
    gap: f32,
) -> (Vec<Point>, Vec<Option<(u32, u32)>>) {
    let has = |c: usize, k: NodeKind| comps[c].0.iter().any(|&i| m.nodes[i].kind == k);
    let all: Vec<usize> = (0..comps.len()).collect();
    let inputs = all.iter().copied().find(|&c| has(c, NodeKind::BoundaryIn));
    let outputs = all.iter().copied().find(|&c| has(c, NodeKind::BoundaryOut));
    let rest: Vec<usize> = all
        .iter()
        .copied()
        .filter(|&c| Some(c) != inputs && Some(c) != outputs)
        .collect();
    let area: f32 = rest
        .iter()
        .map(|&c| (outs[c].w + gap) * (outs[c].h + gap))
        .sum();
    let widest = rest.iter().map(|&c| outs[c].w).fold(0.0, f32::max);
    // module drawings are viewed on landscape screens
    let aspect = if inputs.or(outputs).is_some() {
        1.9
    } else {
        1.5
    };
    let target = widest.max(area.sqrt() * aspect);
    let mut offs = vec![(0.0f32, 0.0f32); comps.len()];
    let mut shelf = vec![None; comps.len()];
    if let (Some(a), Some(b)) = (inputs, outputs)
        && a == b
    {
        offs[a] = (0.0, 0.0);
        shelves(
            m,
            comps,
            &rest,
            outs,
            gap,
            target.max(outs[a].w),
            (0.0, outs[a].h + gap),
            &mut offs,
            &mut shelf,
        );
        return (offs, shelf);
    }
    let mut x = 0.0;
    if let Some(c) = inputs {
        x = outs[c].w + gap;
    }
    if !rest.is_empty() {
        let at = (x, 0.0);
        x += shelves(
            m, comps, &rest, outs, gap, target, at, &mut offs, &mut shelf,
        ) + gap;
    }
    if let Some(c) = outputs {
        offs[c] = (x, 0.0);
    }
    (offs, shelf)
}

fn assemble(m: &Model, geo: Geometry, fallback: bool) -> Placed {
    let mut nodes = Vec::with_capacity(m.nodes.len());
    let mut ports = Vec::new();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut grow = |x: f32, y: f32| {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    };
    for (i, nd) in m.nodes.iter().enumerate() {
        let (x, y) = geo.pos[i];
        nodes.push(PlacedNode {
            id: nd.id,
            rect: Rect {
                x,
                y,
                w: nd.w,
                h: nd.h,
            },
        });
        grow(x, y);
        grow(x + nd.w, y + nd.h);
        for &(p, off) in &m.in_off[i] {
            ports.push(PlacedPort {
                node: nd.id,
                port: p,
                is_input: true,
                x,
                y: y + off,
            });
        }
        for &(p, off) in &m.out_off[i] {
            ports.push(PlacedPort {
                node: nd.id,
                port: p,
                is_input: false,
                x: x + nd.w,
                y: y + off,
            });
        }
    }
    let mut edges = Vec::with_capacity(m.edges.len());
    for (e, mut r) in m.edges.iter().zip(geo.routes) {
        snap_ends(&mut r, &ports_of(m, &geo.pos, e));
        for p in &r {
            grow(p.0, p.1);
        }
        edges.push(PlacedEdge {
            id: e.id,
            points: r,
        });
    }
    let bounds = if nodes.is_empty() {
        Rect::default()
    } else {
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    };
    Placed {
        nodes,
        ports,
        edges,
        bounds,
        fallback,
        skipped_edges: m.skipped.clone(),
    }
}

/// Port positions (source, target) of a resolved edge.
fn ports_of(m: &Model, pos: &[Point], e: &REdge) -> (Point, Point) {
    (
        (pos[e.u].0 + m.nodes[e.u].w, pos[e.u].1 + e.off_u),
        (pos[e.v].0, pos[e.v].1 + e.off_v),
    )
}

/// Make route end points bit-identical to the placed ports (they may differ by rounding),
/// moving the adjacent point along so the polyline stays exactly orthogonal.
fn snap_ends(r: &mut [Point], ends: &(Point, Point)) {
    let n = r.len();
    if n < 2 {
        return;
    }
    let (s, t) = *ends;
    let old = r[0];
    let horiz = old.1 == r[1].1;
    r[0] = s;
    if horiz {
        r[1].1 = s.1;
    } else {
        r[1].0 = s.0;
    }
    if n == 2 {
        // straight segment: keep it exactly orthogonal, end may differ from the port by rounding
        r[1] = if horiz { (t.0, s.1) } else { (s.0, t.1) };
        return;
    }
    let old = r[n - 1];
    r[n - 1] = t;
    if old.1 == r[n - 2].1 {
        r[n - 2].1 = t.1;
    } else {
        r[n - 2].0 = t.0;
    }
}
