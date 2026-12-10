//! Layered layout of one connected component.

use crate::hint::{self, Adj, Order, SLACK_DIV, SLACK_MIN};
use crate::{LayoutOptions, Model, NodeKind, Point, self_loop_route, simplify};
use std::collections::{HashMap, VecDeque};
use std::time::Instant;

pub(crate) struct CompOut {
    /// Parallel to the `nodes` slice, origin normalized to (0, 0).
    pub pos: Vec<Point>,
    /// Parallel to the `edges` slice.
    pub routes: Vec<Vec<Point>>,
    pub w: f32,
    pub h: f32,
    /// Column of every node (parallel to `pos`).
    pub layer: Vec<usize>,
    /// Long wires in the columns they pass: `(local source, offset bits, columns right, y)`.
    pub wires: Vec<(usize, u32, u32, f32)>,
}

fn expired(d: Option<Instant>) -> bool {
    d.is_some_and(|d| Instant::now() > d)
}

/// `nodes`: global node indices; `edges`: indices into `m.edges`; `local`: global -> local node index.
/// A layer wraps when it is taller than this many times the drawing is wide (or this minimum).
const WRAP_RATIO: f32 = 2.0;
const WRAP_MIN: f32 = 1200.0;
/// Target height / width of the drawing after wrapping.
const WRAP_ASPECT: f32 = 0.8;

/// Splits a layer much taller than the drawing is wide (dozens of boxes fed by the same source)
/// into several adjacent layers, in node order, so that the drawing gets closer to landscape.
/// Wires to and from the later columns pass the earlier ones as long edges. Boundary layers
/// never wrap. Deterministic; a no-op for ordinary drawings.
fn wrap_tall_layers(layer: &mut [usize], m: &Model, nodes: &[usize], o: &LayoutOptions) {
    let n = layer.len();
    let mut frozen: Vec<bool> = Vec::new();
    for _ in 0..n {
        let nl = layer.iter().copied().max().unwrap_or(0) + 1;
        frozen.resize(nl, false);
        let mut members: Vec<Vec<usize>> = vec![vec![]; nl];
        for i in 0..n {
            members[layer[i]].push(i);
        }
        let spec = |i: usize| &m.nodes[nodes[i]];
        let height = |l: usize| {
            let c = members[l].len() as f32;
            members[l].iter().map(|&i| spec(i).h).sum::<f32>() + (c - 1.0).max(0.0) * o.node_gap
        };
        let col = |l: usize| {
            let w = members[l].iter().map(|&i| spec(i).w).fold(0.0, f32::max);
            let gap = members[l]
                .iter()
                .map(|&i| spec(i).label_gap + spec(i).label_gap_in)
                .fold(0.0, f32::max);
            w + gap + o.min_layer_gap + 4.0 * o.track_spacing
        };
        let width: f32 = (0..nl).map(col).sum();
        let Some(l) = (0..nl)
            .filter(|&l| !frozen[l] && members[l].len() >= 4)
            .filter(|&l| members[l].iter().all(|&i| spec(i).kind == NodeKind::Normal))
            .max_by(|&a, &b| height(a).total_cmp(&height(b)).then(b.cmp(&a)))
        else {
            return;
        };
        let h = height(l);
        if h <= WRAP_RATIO * width.max(WRAP_MIN) {
            return;
        }
        let c = members[l].len();
        let k = (2..=c / 2)
            .find(|&k| h / k as f32 <= (width + (k - 1) as f32 * col(l)) * WRAP_ASPECT)
            .unwrap_or(c / 2);
        // consecutive runs of about equal height
        let target = h / k as f32;
        let (mut j, mut acc) = (0usize, 0.0f32);
        let mut sub = vec![0usize; n];
        for (p, &i) in members[l].iter().enumerate() {
            let hi = spec(i).h + o.node_gap;
            let left = c - p;
            if acc > 0.0 && j + 1 < k && (acc + hi * 0.5 > target || left < k - j) {
                j += 1;
                acc = 0.0;
            }
            sub[i] = j;
            acc += hi;
        }
        for i in 0..n {
            if layer[i] > l {
                layer[i] += k - 1;
            } else if layer[i] == l {
                layer[i] += sub[i];
            }
        }
        frozen.splice(l..=l, std::iter::repeat_n(true, k));
    }
}

pub(crate) fn layout_component(
    m: &Model,
    nodes: &[usize],
    edges: &[usize],
    local: &[usize],
    o: &LayoutOptions,
    deadline: Option<Instant>,
) -> Option<CompOut> {
    let n = nodes.len();
    let kind = |l: usize| m.nodes[nodes[l]].kind;
    // local edges: (u, v) local indices, parallel to `edges`
    let le: Vec<(usize, usize)> = edges
        .iter()
        .map(|&k| (local[m.edges[k].u], local[m.edges[k].v]))
        .collect();

    // ---- cycle removal (DFS back edges are flipped) and layering (longest path)
    let usable = |k: usize| {
        let (u, v) = le[k];
        u != v && kind(v) != NodeKind::BoundaryIn && kind(u) != NodeKind::BoundaryOut
    };
    let mut out_adj: Vec<Vec<(usize, usize)>> = vec![vec![]; n];
    for k in 0..le.len() {
        if usable(k) {
            out_adj[le[k].0].push((le[k].1, k));
        }
    }
    let prev: Vec<_> = nodes.iter().map(|&g| m.prev[g]).collect();
    let hinted = prev.iter().any(Option::is_some);
    let kept = hinted
        .then(|| hint::cycle_removal(n, &le, usable, &prev))
        .flatten();
    let plain = kept.is_none();
    let mut reversed = kept.unwrap_or_else(|| vec![false; le.len()]);
    let mut state = vec![0u8; n];
    for root in (0..n).filter(|_| plain) {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        let mut stack = vec![(root, 0usize)];
        while let Some(&mut (u, ref mut i)) = stack.last_mut() {
            if *i < out_adj[u].len() {
                let (v, k) = out_adj[u][*i];
                *i += 1;
                match state[v] {
                    0 => {
                        state[v] = 1;
                        stack.push((v, 0));
                    }
                    1 => reversed[k] = true,
                    _ => {}
                }
            } else {
                state[u] = 2;
                stack.pop();
            }
        }
    }
    let mut dag_out: Vec<Vec<usize>> = vec![vec![]; n];
    let mut indeg = vec![0usize; n];
    for k in 0..le.len() {
        if !usable(k) {
            continue;
        }
        let (a, b) = if reversed[k] {
            (le[k].1, le[k].0)
        } else {
            le[k]
        };
        dag_out[a].push(b);
        indeg[b] += 1;
    }
    let mut layer = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    while let Some(u) = q.pop_front() {
        for &v in &dag_out[u] {
            layer[v] = layer[v].max(layer[u] + 1);
            indeg[v] -= 1;
            if indeg[v] == 0 {
                q.push_back(v);
            }
        }
    }
    if hinted {
        let kinds: Vec<NodeKind> = (0..n).map(kind).collect();
        layer = hint::layering(&dag_out, &kinds, &prev);
    }
    let last = (0..n)
        .filter(|&i| kind(i) != NodeKind::BoundaryOut)
        .map(|i| layer[i])
        .max();
    for i in 0..n {
        if kind(i) == NodeKind::BoundaryOut
            && let Some(l) = last
        {
            layer[i] = layer[i].max(l + 1);
        }
    }
    if !hinted {
        wrap_tall_layers(&mut layer, m, nodes, o);
    }
    let nl = layer.iter().copied().max().unwrap_or(0) + 1;
    if expired(deadline) {
        return None;
    }

    // ---- items: real nodes then dummies
    let mut ilayer = layer.clone();
    let mut ih: Vec<f32> = nodes.iter().map(|&g| m.nodes[g].h).collect();
    // segments between adjacent layers
    let mut segs: Vec<(usize, usize, f32, f32, f32)> = Vec::new();
    let mut chains: Vec<Vec<usize>> = vec![vec![]; le.len()];
    // per dummy item: (source node, source offset bits, columns right of the source)
    let mut dummies: Vec<(usize, u32, u32)> = Vec::new();
    // edges leaving the same port share their dummy chain (one trunk, branching late)
    let mut shared: HashMap<(usize, u32, usize), usize> = HashMap::new();
    for k in 0..le.len() {
        let (u, v) = le[k];
        if u == v || layer[u] >= layer[v] {
            continue;
        }
        let e = &m.edges[edges[k]];
        let mut prev = u;
        let mut prev_off = e.off_u;
        for l in layer[u] + 1..layer[v] {
            let key = (u, e.off_u.to_bits(), l);
            let d = match shared.get(&key) {
                Some(&d) => d,
                None => {
                    let d = ilayer.len();
                    ilayer.push(l);
                    ih.push(0.0);
                    dummies.push((u, e.off_u.to_bits(), (l - layer[u]) as u32));
                    shared.insert(key, d);
                    segs.push((prev, d, prev_off, 0.0, e.weight));
                    d
                }
            };
            chains[k].push(d);
            prev = d;
            prev_off = 0.0;
        }
        segs.push((prev, v, prev_off, e.off_v, e.weight));
    }
    let ni = ilayer.len();
    let mut up: Vec<Vec<Adj>> = vec![vec![]; ni];
    let mut down: Vec<Vec<Adj>> = vec![vec![]; ni];
    for &(a, b, oa, ob, w) in &segs {
        down[a].push((b, ob, oa, w));
        up[b].push((a, oa, ob, w));
    }

    // ---- crossing minimization (barycenter sweeps)
    let mut layers: Vec<Vec<usize>> = vec![vec![]; nl];
    for i in 0..ni {
        layers[ilayer[i]].push(i);
    }
    let reorder = |l: usize, adj: &[Vec<Adj>], o: &mut Order| {
        let mut keyed: Vec<(f32, usize, usize)> = o.layers[l]
            .iter()
            .map(|&i| {
                let a = &adj[i];
                let key = if a.is_empty() {
                    o.pos[i] as f32
                } else {
                    a.iter().map(|x| o.pos[x.0] as f32).sum::<f32>() / a.len() as f32
                };
                (key, o.pos[i], i)
            })
            .collect();
        keyed.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        for (p, &(_, _, i)) in keyed.iter().enumerate() {
            o.layers[l][p] = i;
            o.pos[i] = p;
        }
    };
    let sweep = |mut order: Order| -> Option<Order> {
        for it in 0..o.crossing_iterations {
            if it % 2 == 0 {
                for l in 1..nl {
                    reorder(l, &up, &mut order);
                }
            } else {
                for l in (0..nl.saturating_sub(1)).rev() {
                    reorder(l, &down, &mut order);
                }
            }
            if expired(deadline) {
                return None;
            }
        }
        Some(order)
    };
    let free = sweep(Order::new(layers.clone(), ni))?;
    let layers = if !hinted {
        free.layers
    } else {
        // sort keys: previous heights; new items next to their neighbours
        let mut key = hint::node_keys(&prev, &le);
        key.resize(ni, f32::MAX);
        let mut anchored = vec![false; ni];
        for i in 0..n {
            anchored[i] = prev[i].is_some();
        }
        for k in 0..le.len() {
            let (u, v) = le[k];
            for &d in &chains[k] {
                let (src, off, right) = dummies[d - n];
                match m.prev_wires.get(&(nodes[src], off, right)) {
                    Some(&y) => (key[d], anchored[d]) = (y, true),
                    None if !anchored[d] => {
                        let t = right as f32 / (layer[v] - layer[u]) as f32;
                        key[d] = key[u] * (1.0 - t) + key[v] * t;
                    }
                    None => {}
                }
            }
        }
        for l in layers.iter_mut() {
            l.sort_by(|&a, &b| key[a].total_cmp(&key[b]).then(a.cmp(&b)));
        }
        let mut stable = Order::new(layers, ni);
        stable.insert_new(&anchored, &up, &down);
        // keep that order unless it costs too many crossings
        let best = free.crossings(&up);
        let allowed = best + SLACK_MIN.max(best / SLACK_DIV);
        if stable.transpose(allowed, &up, &down) <= allowed {
            stable.layers
        } else {
            let swept = sweep(stable)?;
            if swept.crossings(&up) <= allowed {
                swept.layers
            } else {
                free.layers
            }
        }
    };

    // ---- y coordinates
    let sep = |a: usize, b: usize| {
        if ih[a] == 0.0 && a >= n || ih[b] == 0.0 && b >= n {
            o.track_spacing
        } else {
            o.node_gap
        }
    };
    let place = |layer_items: &[usize], desired: &[f32], y: &mut Vec<f32>| {
        let c = layer_items.len();
        if c == 0 {
            return;
        }
        let mut f = vec![0.0f32; c];
        let mut b = vec![0.0f32; c];
        for i in 0..c {
            f[i] = if i == 0 {
                desired[0]
            } else {
                desired[i].max(
                    f[i - 1] + ih[layer_items[i - 1]] + sep(layer_items[i - 1], layer_items[i]),
                )
            };
        }
        for i in (0..c).rev() {
            b[i] = if i == c - 1 {
                desired[i]
            } else {
                desired[i]
                    .min(b[i + 1] - ih[layer_items[i]] - sep(layer_items[i], layer_items[i + 1]))
            };
        }
        for i in 0..c {
            y[layer_items[i]] = (f[i] + b[i]) / 2.0;
        }
    };
    let mut y = vec![0.0f32; ni];
    for l in &layers {
        let zeros = vec![0.0; l.len()];
        place(l, &zeros, &mut y);
    }
    for it in 0..o.y_iterations {
        let seq: Vec<usize> = if it % 2 == 0 {
            (0..nl).collect()
        } else {
            (0..nl).rev().collect()
        };
        for l in seq {
            let desired: Vec<f32> = layers[l]
                .iter()
                .map(|&i| {
                    let (mut s, mut ws) = (0.0f32, 0.0f32);
                    for &(nb, noff, own, w) in up[i].iter().chain(down[i].iter()) {
                        s += w * (y[nb] + noff - own);
                        ws += w;
                    }
                    if ws > 0.0 { s / ws } else { y[i] }
                })
                .collect();
            place(&layers[l], &desired, &mut y);
        }
        if expired(deadline) {
            return None;
        }
    }

    // ---- straighten: move items onto the level of their strongest neighbour when there is room
    for it in 0..4 {
        let leftward = it % 2 == 0;
        let seq: Vec<usize> = if leftward {
            (0..nl).rev().collect()
        } else {
            (0..nl).collect()
        };
        for l in seq {
            for p in 0..layers[l].len() {
                let i = layers[l][p];
                let (near, far) = if leftward {
                    (&down[i], &up[i])
                } else {
                    (&up[i], &down[i])
                };
                let adj = if near.is_empty() { far } else { near };
                let mut best: Option<(f32, f32)> = None; // (weight, delta)
                for &(nb, noff, own, w) in adj {
                    let d = (y[nb] + noff) - (y[i] + own);
                    if best.is_none_or(|(bw, bd)| w > bw || (w == bw && d.abs() < bd.abs())) {
                        best = Some((w, d));
                    }
                }
                let Some((_, d)) = best else { continue };
                let ny = y[i] + d;
                let above = (p > 0).then(|| layers[l][p - 1]);
                let below = layers[l].get(p + 1).copied();
                let fits = above.is_none_or(|a| ny >= y[a] + ih[a] + sep(a, i) - 1e-3)
                    && below.is_none_or(|b| ny + ih[i] + sep(i, b) <= y[b] + 1e-3);
                if fits {
                    y[i] = ny;
                }
            }
        }
        if expired(deadline) {
            return None;
        }
    }

    // long wires: absorb tiny jogs by moving the (invisible) dummy onto its neighbour's level
    for l in 0..nl {
        for p in 0..layers[l].len() {
            let i = layers[l][p];
            if i < n {
                continue;
            }
            let jog = up[i]
                .iter()
                .chain(&down[i])
                .map(|&(nb, noff, own, _)| (y[nb] + noff) - (y[i] + own))
                .filter(|d| d.abs() > 1e-3 && d.abs() < o.track_spacing)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()));
            let Some(d) = jog else { continue };
            let ny = y[i] + d;
            let fits = (p == 0 || ny >= y[layers[l][p - 1]] + ih[layers[l][p - 1]] + 4.0)
                && layers[l].get(p + 1).is_none_or(|&b| ny + 4.0 <= y[b]);
            if fits {
                y[i] = ny;
            }
        }
    }

    // ---- vertical runs per gap (gap g lies left of layer g)
    let bottom = (0..ni).map(|i| y[i] + ih[i]).fold(f32::MIN, f32::max);
    let port_y = |k: usize| -> (f32, f32) {
        let e = &m.edges[edges[k]];
        (y[le[k].0] + e.off_u, y[le[k].1] + e.off_v)
    };
    // feedback edges run below the drawing, one lane per source port
    let mut lane = vec![0.0f32; le.len()];
    let mut lanes: HashMap<(usize, u32), f32> = HashMap::new();
    for k in 0..le.len() {
        let (u, v) = le[k];
        if u != v && layer[u] >= layer[v] {
            let next = bottom + o.node_gap + o.track_spacing * lanes.len() as f32;
            lane[k] = *lanes
                .entry((u, m.edges[edges[k]].off_u.to_bits()))
                .or_insert(next);
        }
    }
    let mut trunks: Vec<Vec<Trunk>> = (0..=nl).map(|_| Vec::new()).collect();
    let mut trunk_of: Vec<Vec<(usize, usize)>> = vec![vec![]; le.len()];
    let mut index: HashMap<(usize, usize, u32, u32, u8), usize> = HashMap::new();
    let mut path_y: Vec<Vec<f32>> = vec![vec![]; le.len()];
    for k in 0..le.len() {
        let (u, v) = le[k];
        if u == v {
            continue;
        }
        let (ys, yt) = port_y(k);
        let off = m.edges[edges[k]].off_u.to_bits();
        let mut runs: Vec<Run> = Vec::new();
        if layer[u] < layer[v] {
            let mut p = vec![ys];
            p.extend(chains[k].iter().map(|&d| y[d]));
            p.push(yt);
            for i in 0..p.len() - 1 {
                runs.push((layer[u] + 1 + i, p[i], [(p[i], false), (p[i + 1], true)], 0));
            }
            path_y[k] = p;
        } else {
            runs.push((layer[u] + 1, ys, [(ys, false), (lane[k], false)], 1));
            runs.push((layer[v], yt, [(lane[k], true), (yt, true)], 2));
        }
        for (g, from, stubs, kind) in runs {
            let t = *index
                .entry((g, u, off, from.to_bits(), kind))
                .or_insert_with(|| {
                    trunks[g].push(Trunk::default());
                    trunks[g].len() - 1
                });
            for s in stubs {
                trunks[g][t].add(s);
            }
            trunk_of[k].push((g, t));
        }
    }
    // slot of every trunk that actually bends
    let slots: Vec<(Vec<usize>, usize)> = trunks.iter().map(|t| order_trunks(t)).collect();

    // ---- x coordinates
    // label space at the left and right end of every gap
    let mut reserve = vec![0.0f32; nl + 1];
    let mut reserve_in = vec![0.0f32; nl + 1];
    let mut colw = vec![0.0f32; nl];
    for i in 0..n {
        let nd = &m.nodes[nodes[i]];
        colw[layer[i]] = colw[layer[i]].max(nd.w);
        reserve[layer[i] + 1] = reserve[layer[i] + 1].max(nd.label_gap);
        reserve_in[layer[i]] = reserve_in[layer[i]].max(nd.label_gap_in);
    }
    let gapw: Vec<f32> = (0..=nl)
        .map(|g| {
            o.min_layer_gap
                .max(reserve[g] + reserve_in[g] + (slots[g].1 as f32 + 1.0) * o.track_spacing)
        })
        .collect();
    let mut gapx = vec![0.0f32; nl + 1];
    let mut colx = vec![0.0f32; nl];
    let mut cur = 0.0;
    for g in 0..=nl {
        gapx[g] = cur;
        cur += gapw[g];
        if g < nl {
            colx[g] = cur;
            cur += colw[g];
        }
    }
    // nodes are centred in their column
    let ix = |i: usize| {
        let w = if i < n { m.nodes[nodes[i]].w } else { 0.0 };
        colx[ilayer[i]] + (colw[ilayer[i]] - w) * 0.5
    };
    let nd_x = ix;
    let track: Vec<Vec<f32>> = trunk_of
        .iter()
        .map(|v| {
            v.iter()
                .map(|&(g, t)| {
                    let (order, count) = &slots[g];
                    let free = gapw[g] - reserve[g] - reserve_in[g];
                    gapx[g] + reserve[g] + free * (order[t] as f32 + 1.0) / (*count as f32 + 1.0)
                })
                .collect()
        })
        .collect();

    let mut loop_rank = vec![0usize; n];
    let mut routes = Vec::with_capacity(le.len());
    for k in 0..le.len() {
        let (u, v) = le[k];
        let e = &m.edges[edges[k]];
        if u == v {
            let r = loop_rank[u];
            loop_rank[u] += 1;
            routes.push(self_loop_route(
                nd_x(u),
                y[u],
                m.nodes[nodes[u]].w,
                e.off_u,
                e.off_v,
                r,
            ));
            continue;
        }
        let xs = nd_x(u) + m.nodes[nodes[u]].w;
        let xt = nd_x(v);
        let mut pts = Vec::new();
        if layer[u] < layer[v] {
            let p = &path_y[k];
            // level the wire currently runs at; a straight run needs no track
            let mut level = p[0];
            pts.push((xs, level));
            for i in 0..p.len() - 1 {
                if (p[i + 1] - level).abs() > 1e-3 {
                    pts.push((track[k][i], level));
                    level = p[i + 1];
                    pts.push((track[k][i], level));
                }
            }
            pts.push((xt, level));
        } else {
            let (ys, yt) = port_y(k);
            pts.push((xs, ys));
            pts.push((track[k][0], ys));
            pts.push((track[k][0], lane[k]));
            pts.push((track[k][1], lane[k]));
            pts.push((track[k][1], yt));
            pts.push((xt, yt));
        }
        routes.push(simplify(pts));
    }

    // ---- normalize
    let mut npos: Vec<Point> = (0..n).map(|i| (ix(i), y[i])).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (i, p) in npos.iter().enumerate() {
        let nd = &m.nodes[nodes[i]];
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0 + nd.w);
        y1 = y1.max(p.1 + nd.h);
    }
    // reserved label space at the outer edges belongs to the component
    for (i, p) in npos.iter().enumerate() {
        let nd = &m.nodes[nodes[i]];
        if nd.label_gap_in > 0.0 {
            x0 = x0.min(p.0 - nd.label_gap_in);
        }
        if nd.label_gap > 0.0 {
            x1 = x1.max(p.0 + nd.w + nd.label_gap);
        }
    }
    for r in &routes {
        for p in r {
            x0 = x0.min(p.0);
            y0 = y0.min(p.1);
            x1 = x1.max(p.0);
            y1 = y1.max(p.1);
        }
    }
    for p in npos.iter_mut() {
        *p = (p.0 - x0, p.1 - y0);
    }
    for r in routes.iter_mut() {
        for p in r.iter_mut() {
            *p = (p.0 - x0, p.1 - y0);
        }
    }
    let wires = dummies
        .iter()
        .enumerate()
        .map(|(d, &(src, off, right))| (src, off, right, y[n + d] - y0))
        .collect();
    Some(CompOut {
        layer,
        wires,
        pos: npos,
        routes,
        w: x1 - x0,
        h: y1 - y0,
    })
}

/// One vertical run of one edge: `(gap, level it starts at, its two stubs, kind)`.
type Run = (usize, f32, [(f32, bool); 2], u8);

/// A vertical wire run inside one gap, shared by all edges leaving one port.
#[derive(Default)]
struct Trunk {
    /// Horizontal stubs `(y, leaves to the right)`.
    stubs: Vec<(f32, bool)>,
    lo: f32,
    hi: f32,
}

impl Trunk {
    fn add(&mut self, s: (f32, bool)) {
        if self.stubs.is_empty() {
            (self.lo, self.hi) = (s.0, s.0);
        }
        self.lo = self.lo.min(s.0);
        self.hi = self.hi.max(s.0);
        if !self.stubs.contains(&s) {
            self.stubs.push(s);
        }
    }
    fn bends(&self) -> bool {
        self.hi - self.lo > 1e-3
    }
    /// Wire crossings caused by putting `self` left of `other`.
    fn crossings(&self, other: &Trunk) -> usize {
        let inside = |y: f32, t: &Trunk| y > t.lo + 1e-3 && y < t.hi - 1e-3;
        self.stubs
            .iter()
            .filter(|s| s.1 && inside(s.0, other))
            .count()
            + other
                .stubs
                .iter()
                .filter(|s| !s.1 && inside(s.0, self))
                .count()
    }
}

/// Left-to-right slot of each trunk (straight ones share slot 0) and the number of slots, chosen
/// greedily to cross few wires.
fn order_trunks(t: &[Trunk]) -> (Vec<usize>, usize) {
    let mut ids: Vec<usize> = (0..t.len()).filter(|&i| t[i].bends()).collect();
    ids.sort_by(|&a, &b| {
        t[a].lo
            .total_cmp(&t[b].lo)
            .then(t[a].hi.total_cmp(&t[b].hi))
            .then(a.cmp(&b))
    });
    let mut order: Vec<usize> = Vec::with_capacity(ids.len());
    if ids.len() <= 160 {
        for i in ids {
            // cost of inserting at position p, updated incrementally
            let mut cost: i64 = order.iter().map(|&o| t[i].crossings(&t[o]) as i64).sum();
            let (mut best, mut at) = (cost, 0);
            for (p, &o) in order.iter().enumerate() {
                cost += t[o].crossings(&t[i]) as i64 - t[i].crossings(&t[o]) as i64;
                if cost < best {
                    (best, at) = (cost, p + 1);
                }
            }
            order.insert(at, i);
        }
    } else {
        order = ids;
    }
    let mut slot = vec![0usize; t.len()];
    for (s, &i) in order.iter().enumerate() {
        slot[i] = s;
    }
    (slot, order.len())
}
