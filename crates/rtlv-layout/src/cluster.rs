//! Clusters (ADR-0015 expanded instance groups): sets of nodes laid out as a fixed grid inside a
//! framed region. The layered layout sees each cluster as one node; its members are then placed
//! on the grid, and wires entering the region continue from the frame edge through the free
//! channels between the grid cells to their member (fanning out from a shared entry).

use std::collections::{BTreeMap, HashMap};

use crate::{
    EdgeSpec, LayoutInput, NodeId, NodeSpec, OrderHint, Placed, PlacedEdge, PlacedNode, PlacedPort,
    Point, PortId, PortSpec, Rect, layout_hinted, port_offsets, simplify,
};

/// A set of nodes drawn as a grid in a framed region.
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    /// Id of the region as one node of the layered layout (and in the order hint). Must not be
    /// the id of an input node.
    pub id: NodeId,
    /// Member nodes in reading order (row by row). Unknown ids and nodes already in an earlier
    /// cluster are ignored.
    pub members: Vec<NodeId>,
    /// Grid columns; 0 = `ceil(sqrt(members))`.
    pub columns: usize,
    /// Free space above the grid inside the frame (its header).
    pub header: f32,
    /// Inner margin of the frame around the grid.
    pub pad: f32,
    /// Horizontal and vertical gap between grid cells (the routing channels).
    pub gap: (f32, f32),
}

impl Cluster {
    /// Columns of a grid of `n` cells: about the square root.
    pub fn default_columns(n: usize) -> usize {
        let mut c = (n as f64).sqrt().floor() as usize;
        while c * c < n {
            c += 1;
        }
        c.max(1)
    }
}

/// Result of [`layout_clustered`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClusteredLayout {
    /// Every input node (members on their grid), ports and full wire routes.
    pub placed: Placed,
    /// Order of the layered layout (clusters under their own id).
    pub order: OrderHint,
    /// Frame of each cluster, in the order of the `clusters` argument (empty rect for a cluster
    /// without members).
    pub frames: Vec<Rect>,
}

/// `(node, port)` end of an edge.
type End = (NodeId, PortId);

struct Grid {
    id: NodeId,
    cols: usize,
    col_x: Vec<f32>,
    col_w: Vec<f32>,
    row_y: Vec<f32>,
    w: f32,
    h: f32,
    pad: f32,
    header: f32,
    gap: (f32, f32),
}

impl Grid {
    fn cell(&self, k: usize) -> (usize, usize) {
        (k / self.cols, k % self.cols)
    }
    /// x of the channel left of column `c` (relative to the frame).
    fn left_channel(&self, c: usize) -> f32 {
        if c == 0 {
            self.pad * 0.5
        } else {
            self.col_x[c] - self.gap.0 * 0.5
        }
    }
    /// x of the channel right of column `c`.
    fn right_channel(&self, c: usize) -> f32 {
        if c + 1 >= self.col_x.len() {
            self.w - self.pad * 0.5
        } else {
            self.col_x[c] + self.col_w[c] + self.gap.0 * 0.5
        }
    }
    /// y of the free row above row `r`.
    fn row_channel(&self, r: usize) -> f32 {
        if r == 0 {
            self.header + self.pad * 0.5
        } else {
            self.row_y[r] - self.gap.1 * 0.5
        }
    }
}

fn grid(c: &Cluster, members: &[usize], nodes: &[NodeSpec]) -> Grid {
    let n = members.len();
    let cols = if c.columns == 0 {
        Cluster::default_columns(n)
    } else {
        c.columns
    }
    .clamp(1, n.max(1));
    let rows = n.div_ceil(cols).max(1);
    let mut col_w = vec![0.0f32; cols];
    let mut row_h = vec![0.0f32; rows];
    for (k, &i) in members.iter().enumerate() {
        let (r, cc) = (k / cols, k % cols);
        col_w[cc] = col_w[cc].max(nodes[i].w);
        row_h[r] = row_h[r].max(nodes[i].h);
    }
    let mut col_x = Vec::with_capacity(cols);
    let mut x = c.pad;
    for w in &col_w {
        col_x.push(x);
        x += w + c.gap.0;
    }
    let w = x - c.gap.0 + c.pad;
    let mut row_y = Vec::with_capacity(rows);
    let mut y = c.header + c.pad;
    for h in &row_h {
        row_y.push(y);
        y += h + c.gap.1;
    }
    let h = y - c.gap.1 + c.pad;
    Grid {
        id: c.id,
        cols,
        col_x,
        col_w,
        row_y,
        w: w.max(2.0 * c.pad),
        h: h.max(c.header + 2.0 * c.pad),
        pad: c.pad,
        header: c.header,
        gap: c.gap,
    }
}

/// Per-channel track offset: several wires through one channel run side by side.
fn lane(slot: usize, room: f32, track: f32) -> f32 {
    let lanes = ((room / track.max(1.0)).floor() as usize).max(1);
    let k = slot % lanes;
    // centre lane first, then alternating outwards
    let step = (k as f32 / 2.0).ceil() * if k % 2 == 1 { -1.0 } else { 1.0 };
    let half = (lanes as f32 - 1.0) * 0.5;
    (step.clamp(-half, half)) * track
}

/// Layered layout of `input` where every cluster is one node; the members then fill a grid
/// inside its frame. Wires to members enter at the frame edge (one entry per outside source on
/// the left, per outside target on the right) and run through the channels between the cells.
/// Without clusters this is exactly [`layout_hinted`]. Deterministic.
pub fn layout_clustered(
    input: &LayoutInput,
    clusters: &[Cluster],
    hint: Option<&OrderHint>,
) -> ClusteredLayout {
    let index: HashMap<NodeId, usize> = input
        .nodes
        .iter()
        .enumerate()
        .rev()
        .map(|(i, n)| (n.id, i))
        .collect();
    let mut owner: HashMap<usize, (usize, usize)> = HashMap::new(); // node -> (grid, cell)
    let mut grids: Vec<Grid> = Vec::new();
    let mut frame_of: Vec<Option<usize>> = Vec::with_capacity(clusters.len());
    for c in clusters {
        let mut members = Vec::new();
        for m in &c.members {
            if let Some(&i) = index.get(m)
                && !owner.contains_key(&i)
                && !index.contains_key(&c.id)
            {
                owner.insert(i, (grids.len(), members.len()));
                members.push(i);
            }
        }
        if members.is_empty() {
            frame_of.push(None);
            continue;
        }
        frame_of.push(Some(grids.len()));
        grids.push(grid(c, &members, &input.nodes));
    }
    if grids.is_empty() {
        let (placed, order) = layout_hinted(input, hint);
        return ClusteredLayout {
            placed,
            order,
            frames: vec![Rect::default(); clusters.len()],
        };
    }

    // ---- the reduced graph: one node per cluster -------------------------------------------
    let offs_in: Vec<Vec<(PortId, f32)>> =
        input.nodes.iter().map(|n| port_offsets(n, true)).collect();
    let offs_out: Vec<Vec<(PortId, f32)>> =
        input.nodes.iter().map(|n| port_offsets(n, false)).collect();
    let port_off = |i: usize, p: PortId, inp: bool| {
        let v = if inp { &offs_in[i] } else { &offs_out[i] };
        v.iter().find(|x| x.0 == p).map(|x| x.1)
    };
    let member_y = |i: usize, p: PortId, inp: bool| -> Option<f32> {
        let (g, k) = owner[&i];
        let gr = &grids[g];
        Some(gr.row_y[gr.cell(k).0] + port_off(i, p, inp)?)
    };
    // super ports: key -> (port id, sum of member port y, count)
    type PortKey = (bool, NodeId, PortId);
    let mut sports: Vec<BTreeMap<PortKey, (PortId, f32, u32)>> = vec![BTreeMap::new(); grids.len()];
    enum Kind {
        Plain,
        Internal,
        Out,
        In,
        Across,
    }
    let mut kinds: Vec<Kind> = Vec::with_capacity(input.edges.len());
    let mut redges: Vec<EdgeSpec> = Vec::new();
    let mut reduced_ends: HashMap<u32, (End, End)> = HashMap::new();
    for e in &input.edges {
        let (u, v) = (index.get(&e.from.0), index.get(&e.to.0));
        let (gu, gv) = (
            u.and_then(|u| owner.get(u)).map(|o| o.0),
            v.and_then(|v| owner.get(v)).map(|o| o.0),
        );
        let ok = u.is_some_and(|&u| port_off(u, e.from.1, false).is_some())
            && v.is_some_and(|&v| port_off(v, e.to.1, true).is_some());
        if !ok || (gu.is_none() && gv.is_none()) {
            kinds.push(Kind::Plain);
            redges.push(e.clone());
            continue;
        }
        let (u, v) = (*u.unwrap(), *v.unwrap());
        if gu.is_some() && gu == gv {
            kinds.push(Kind::Internal);
            continue;
        }
        // reduced ends
        let mut from = e.from;
        let mut to = e.to;
        if let Some(g) = gu {
            // leaves the cluster on its right side: one exit per outside target
            let key = (false, e.to.0, e.to.1);
            let n = sports[g].len() as PortId;
            let y = member_y(u, e.from.1, false).unwrap_or(0.0);
            let s = sports[g].entry(key).or_insert((n, 0.0, 0));
            s.1 += y;
            s.2 += 1;
            from = (grids[g].id, s.0);
        }
        if let Some(g) = gv {
            let key = (true, e.from.0, e.from.1);
            let n = sports[g].len() as PortId;
            let y = member_y(v, e.to.1, true).unwrap_or(0.0);
            let s = sports[g].entry(key).or_insert((n, 0.0, 0));
            s.1 += y;
            s.2 += 1;
            to = (grids[g].id, s.0);
        }
        // a wire between two clusters: the target side keys on the source member, the
        // source side on the target member, so both are known before the reduced edge exists
        kinds.push(match (gu, gv) {
            (Some(_), Some(_)) => Kind::Across,
            (Some(_), None) => Kind::Out,
            _ => Kind::In,
        });
        reduced_ends.insert(e.id, (from, to));
        redges.push(EdgeSpec { from, to, ..*e });
    }
    let mut rnodes: Vec<NodeSpec> = Vec::with_capacity(input.nodes.len());
    let mut placed_grid = vec![false; grids.len()];
    for (i, n) in input.nodes.iter().enumerate() {
        match owner.get(&i) {
            None => rnodes.push(n.clone()),
            Some(&(g, _)) if !placed_grid[g] => {
                // the cluster takes the place of its first member in the node order
                placed_grid[g] = true;
                let gr = &grids[g];
                let mut s = NodeSpec::new(gr.id, gr.w, gr.h);
                for (&(inp, _, _), &(id, sum, cnt)) in &sports[g] {
                    let spec = PortSpec {
                        id,
                        order_hint: (sum / cnt.max(1) as f32).round() as i32,
                    };
                    if inp {
                        s.in_ports.push(spec);
                    } else {
                        s.out_ports.push(spec);
                    }
                }
                rnodes.push(s);
            }
            Some(_) => {}
        }
    }
    let reduced = LayoutInput {
        nodes: rnodes,
        edges: redges,
        options: input.options.clone(),
    };
    let (rp, order) = layout_hinted(&reduced, hint);

    // ---- expand ------------------------------------------------------------------------------
    let rect_of: HashMap<NodeId, Rect> = rp.nodes.iter().map(|n| (n.id, n.rect)).collect();
    let frames: Vec<Rect> = grids
        .iter()
        .map(|g| rect_of.get(&g.id).copied().unwrap_or_default())
        .collect();
    let mut nodes = Vec::with_capacity(input.nodes.len());
    let mut ports = Vec::new();
    let rports: HashMap<(NodeId, PortId, bool), Point> = rp
        .ports
        .iter()
        .map(|p| ((p.node, p.port, p.is_input), (p.x, p.y)))
        .collect();
    let mut pos: Vec<Rect> = Vec::with_capacity(input.nodes.len());
    for (i, n) in input.nodes.iter().enumerate() {
        let rect = match owner.get(&i) {
            Some(&(g, k)) => {
                let gr = &grids[g];
                let f = frames[g];
                let (r, c) = gr.cell(k);
                Rect {
                    x: f.x + gr.col_x[c],
                    y: f.y + gr.row_y[r],
                    w: n.w,
                    h: n.h,
                }
            }
            None => rect_of.get(&n.id).copied().unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                w: n.w,
                h: n.h,
            }),
        };
        pos.push(rect);
        nodes.push(PlacedNode { id: n.id, rect });
        for &(p, off) in &offs_in[i] {
            ports.push(PlacedPort {
                node: n.id,
                port: p,
                is_input: true,
                x: rect.x,
                y: rect.y + off,
            });
        }
        for &(p, off) in &offs_out[i] {
            ports.push(PlacedPort {
                node: n.id,
                port: p,
                is_input: false,
                x: rect.x + rect.w,
                y: rect.y + off,
            });
        }
    }
    let rroute: HashMap<u32, &Vec<Point>> = rp.edges.iter().map(|e| (e.id, &e.points)).collect();
    let track = input.options.track_spacing.max(1.0);
    let port_at = |i: usize, p: PortId, inp: bool| -> Point {
        let r = pos[i];
        let off = port_off(i, p, inp).unwrap_or(0.0);
        (if inp { r.x } else { r.x + r.w }, r.y + off)
    };
    // inside a frame: from the left edge point `at` to member input port `q`
    let enter = |g: usize, at: Point, q: Point, k: usize, slot: usize| -> Vec<Point> {
        let gr = &grids[g];
        let f = frames[g];
        let (r, c) = gr.cell(k);
        let lx = f.x + gr.left_channel(0) + lane(slot, gr.pad * 0.8, track);
        if c == 0 {
            return vec![at, (lx, at.1), (lx, q.1), q];
        }
        let ry = f.y + gr.row_channel(r) + lane(slot, gr.gap.1 * 0.8, track);
        let cx = f.x + gr.left_channel(c) + lane(slot, gr.gap.0 * 0.8, track);
        vec![at, (lx, at.1), (lx, ry), (cx, ry), (cx, q.1), q]
    };
    // inside a frame: from member output port `q` to the right edge point `at`
    let leave = |g: usize, q: Point, at: Point, k: usize, slot: usize| -> Vec<Point> {
        let gr = &grids[g];
        let f = frames[g];
        let (r, c) = gr.cell(k);
        let last = gr.cols - 1;
        let rx = f.x + gr.right_channel(last) + lane(slot, gr.pad * 0.8, track);
        if c == last {
            return vec![q, (rx, q.1), (rx, at.1), at];
        }
        let ry = f.y + gr.row_channel(r) + lane(slot, gr.gap.1 * 0.8, track);
        let cx = f.x + gr.right_channel(c) + lane(slot, gr.gap.0 * 0.8, track);
        vec![q, (cx, q.1), (cx, ry), (rx, ry), (rx, at.1), at]
    };
    let mut edges = Vec::with_capacity(input.edges.len());
    let mut skipped = Vec::new();
    for (e, kind) in input.edges.iter().zip(&kinds) {
        let pts: Option<Vec<Point>> = match kind {
            Kind::Plain => rroute.get(&e.id).map(|p| p.to_vec()),
            Kind::Internal => {
                let (u, v) = (index[&e.from.0], index[&e.to.0]);
                let (g, ku) = owner[&u];
                let kv = owner[&v].1;
                let gr = &grids[g];
                let f = frames[g];
                let (s, t) = (port_at(u, e.from.1, false), port_at(v, e.to.1, true));
                let ((_, cu), (rv, cv)) = (gr.cell(ku), gr.cell(kv));
                let slot = ku;
                let ax = f.x + gr.right_channel(cu) + lane(slot, gr.gap.0 * 0.8, track);
                let bx = f.x + gr.left_channel(cv) + lane(slot, gr.gap.0 * 0.8, track);
                let ry = f.y + gr.row_channel(rv) + lane(slot, gr.gap.1 * 0.8, track);
                Some(if cv == cu + 1 {
                    vec![s, (ax, s.1), (ax, t.1), t]
                } else {
                    vec![s, (ax, s.1), (ax, ry), (bx, ry), (bx, t.1), t]
                })
            }
            Kind::In | Kind::Out | Kind::Across => {
                let (from, to) = reduced_ends[&e.id];
                rroute.get(&e.id).map(|route| {
                    let mut pts: Vec<Point> = route.to_vec();
                    let (u, v) = (index[&e.from.0], index[&e.to.0]);
                    if let Some(&(g, k)) = owner.get(&u) {
                        let at = rports
                            .get(&(from.0, from.1, false))
                            .copied()
                            .unwrap_or(pts[0]);
                        let mut head =
                            leave(g, port_at(u, e.from.1, false), at, k, from.1 as usize);
                        head.pop();
                        head.extend(pts);
                        pts = head;
                    }
                    if let Some(&(g, k)) = owner.get(&v) {
                        let at = rports
                            .get(&(to.0, to.1, true))
                            .copied()
                            .unwrap_or(*pts.last().unwrap());
                        let tail = enter(g, at, port_at(v, e.to.1, true), k, to.1 as usize);
                        pts.pop();
                        pts.extend(tail);
                    }
                    pts
                })
            }
        };
        match pts {
            Some(p) => edges.push(PlacedEdge {
                id: e.id,
                points: simplify(p),
            }),
            None => skipped.push(e.id),
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let rects = pos.iter().chain(frames.iter());
    for r in rects {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.w);
        y1 = y1.max(r.y + r.h);
    }
    for p in edges.iter().flat_map(|e| &e.points) {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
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
    ClusteredLayout {
        placed: Placed {
            nodes,
            ports,
            edges,
            bounds,
            fallback: rp.fallback,
            skipped_edges: skipped,
        },
        order,
        frames: frame_of
            .iter()
            .map(|g| g.map_or(Rect::default(), |g| frames[g]))
            .collect(),
    }
}
