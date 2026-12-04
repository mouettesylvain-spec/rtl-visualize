//! Order hint (ADR-0009): keep a new version of a graph close to the previous drawing.
//!
//! The hint records, per node, where the previous layout put it. It steers four decisions and
//! nothing else: which edge of a cycle is drawn backwards, the order inside a column, the
//! column of nodes nothing feeds, and the packing order of disconnected components.

use crate::{NodeId, NodeKind, PortId};
use std::collections::BTreeMap;

/// Where a layout put one node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NodeOrder {
    /// Connected component (only nodes of one component have comparable layers).
    pub component: u32,
    /// Column inside the component, left to right.
    pub layer: u32,
    /// Vertical centre in layout coordinates.
    pub y: f32,
    /// `(row, column)` of a component that was shelf packed (`None` for the boundary ones).
    pub shelf: Option<(u32, u32)>,
}

/// Previous layer and order of nodes (and long wires), keyed by the caller's ids. Produced by
/// [`crate::layout_hinted`]; a caller whose ids change between versions translates the keys.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrderHint {
    pub nodes: BTreeMap<NodeId, NodeOrder>,
    /// Level of a long wire in a column it only passes:
    /// `(source node, source port, columns right of the source) -> y`.
    pub wires: BTreeMap<(NodeId, PortId, u32), f32>,
}

impl OrderHint {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// Crossings (between adjacent columns) the order-preserving result may have on top of the
/// result computed without the hint's order: `max(SLACK_MIN, free / SLACK_DIV)`.
pub const SLACK_MIN: usize = 2;
pub const SLACK_DIV: usize = 4;

/// Work limit of the incremental cycle removal (`undecided edges * graph size`).
const CYCLE_WORK: usize = 30_000_000;
/// Work limit of the insertion search for new items (`new items * column length`, summed).
const INSERT_WORK: usize = 200_000;

/// Adjacency entry of the sugiyama stage; only the neighbour item matters here.
pub(crate) type Adj = (usize, f32, f32, f32);

/// Edges to draw backwards, preferring the previous orientation: edges that ran left to right
/// stay, then new edges, then former backward edges, each flipped only if it would close a
/// cycle. `None` when that would be too slow (the caller uses its plain cycle removal).
pub(crate) fn cycle_removal(
    n: usize,
    edges: &[(usize, usize)],
    usable: impl Fn(usize) -> bool,
    prev: &[Option<NodeOrder>],
) -> Option<Vec<bool>> {
    let class = |k: usize| -> u8 {
        let (u, v) = edges[k];
        match (prev[u], prev[v]) {
            (Some(a), Some(b)) if a.component == b.component && a.layer < b.layer => 0,
            (Some(a), Some(b)) if a.component == b.component && a.layer > b.layer => 2,
            _ => 1,
        }
    };
    let mut list: Vec<(u8, usize)> = (0..edges.len())
        .filter(|&k| usable(k))
        .map(|k| (class(k), k))
        .collect();
    list.sort_unstable();
    let undecided = list.iter().filter(|e| e.0 > 0).count();
    if undecided.saturating_mul(n + list.len()) > CYCLE_WORK {
        return None;
    }
    let mut dag: Vec<Vec<usize>> = vec![vec![]; n];
    let mut reversed = vec![false; edges.len()];
    let mut seen = vec![usize::MAX; n];
    let mut stack = Vec::new();
    for (i, &(c, k)) in list.iter().enumerate() {
        let (u, v) = edges[k];
        if c > 0 {
            // does `v` already reach `u`?
            stack.clear();
            stack.push(v);
            seen[v] = i;
            while let Some(a) = stack.pop() {
                if a == u {
                    reversed[k] = true;
                    break;
                }
                for &b in &dag[a] {
                    if seen[b] != i {
                        seen[b] = i;
                        stack.push(b);
                    }
                }
            }
        }
        let (a, b) = if reversed[k] { (v, u) } else { (u, v) };
        dag[a].push(b);
    }
    Some(reversed)
}

/// Longest-path layering that keeps the column of nodes nothing feeds: a known one stays where it
/// was, and new nodes with only new nodes upstream move next to what they feed.
pub(crate) fn layering(
    dag_out: &[Vec<usize>],
    kinds: &[NodeKind],
    prev: &[Option<NodeOrder>],
) -> Vec<usize> {
    let n = dag_out.len();
    let mut indeg = vec![0usize; n];
    for v in dag_out.iter().flatten() {
        indeg[*v] += 1;
    }
    let mut layer = vec![0usize; n];
    for i in 0..n {
        if indeg[i] == 0
            && !dag_out[i].is_empty()
            && kinds[i] == NodeKind::Normal
            && let Some(p) = prev[i]
        {
            layer[i] = (p.layer as usize).min(n);
        }
    }
    let mut topo: Vec<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    // no known node upstream
    let mut fresh: Vec<bool> = prev.iter().map(Option::is_none).collect();
    let mut head = 0;
    while head < topo.len() {
        let u = topo[head];
        head += 1;
        for &v in &dag_out[u] {
            layer[v] = layer[v].max(layer[u] + 1);
            fresh[v] &= fresh[u];
            indeg[v] -= 1;
            if indeg[v] == 0 {
                topo.push(v);
            }
        }
    }
    for &u in topo.iter().rev() {
        if fresh[u]
            && kinds[u] == NodeKind::Normal
            && let Some(l) = dag_out[u].iter().map(|&v| layer[v]).min()
        {
            layer[u] = layer[u].max(l.saturating_sub(1));
        }
    }
    layer
}

/// Fills the sort keys of unknown nodes with the mean of their known neighbours (spreading along
/// chains of new nodes); what stays unknown goes last.
pub(crate) fn node_keys(prev: &[Option<NodeOrder>], edges: &[(usize, usize)]) -> Vec<f32> {
    let mut key: Vec<Option<f32>> = prev.iter().map(|p| p.map(|p| p.y)).collect();
    let mut near: Vec<Vec<usize>> = vec![vec![]; prev.len()];
    for &(u, v) in edges {
        if u != v {
            near[u].push(v);
            near[v].push(u);
        }
    }
    let mut todo: Vec<usize> = (0..key.len()).filter(|&i| key[i].is_none()).collect();
    loop {
        let found: Vec<(usize, f32)> = todo
            .iter()
            .filter_map(|&i| {
                let known: Vec<f32> = near[i].iter().filter_map(|&j| key[j]).collect();
                (!known.is_empty()).then(|| (i, known.iter().sum::<f32>() / known.len() as f32))
            })
            .collect();
        if found.is_empty() {
            break;
        }
        for (i, k) in found {
            key[i] = Some(k);
        }
        todo.retain(|&i| key[i].is_none());
    }
    key.into_iter().map(|k| k.unwrap_or(f32::MAX)).collect()
}

/// Column contents and the position of every item in its column.
#[derive(Clone)]
pub(crate) struct Order {
    pub layers: Vec<Vec<usize>>,
    pub pos: Vec<usize>,
}

impl Order {
    pub fn new(layers: Vec<Vec<usize>>, items: usize) -> Self {
        let mut o = Order {
            layers,
            pos: vec![0; items],
        };
        for l in 0..o.layers.len() {
            o.renumber(l);
        }
        o
    }
    fn renumber(&mut self, l: usize) {
        for (p, &i) in self.layers[l].iter().enumerate() {
            self.pos[i] = p;
        }
    }

    /// Wire crossings between adjacent columns.
    pub fn crossings(&self, up: &[Vec<Adj>]) -> usize {
        let mut total = 0;
        let mut tree: Vec<usize> = Vec::new();
        let mut segs: Vec<(usize, usize)> = Vec::new();
        for l in 1..self.layers.len() {
            segs.clear();
            for &b in &self.layers[l] {
                segs.extend(up[b].iter().map(|a| (self.pos[a.0], self.pos[b])));
            }
            segs.sort_unstable();
            tree.clear();
            tree.resize(self.layers[l].len() + 1, 0);
            for (seen, &(_, b)) in segs.iter().enumerate() {
                // segments before this one ending strictly below it cross it
                let (mut i, mut not_below) = (b + 1, 0);
                while i > 0 {
                    not_below += tree[i];
                    i &= i - 1;
                }
                total += seen - not_below;
                let mut i = b + 1;
                while i < tree.len() {
                    tree[i] += 1;
                    i += i & i.wrapping_neg();
                }
            }
        }
        total
    }

    /// Sorted neighbour positions of an item, per side.
    fn sides(&self, i: usize, up: &[Vec<Adj>], down: &[Vec<Adj>]) -> [Vec<usize>; 2] {
        [up, down].map(|adj| {
            let mut v: Vec<usize> = adj[i].iter().map(|a| self.pos[a.0]).collect();
            v.sort_unstable();
            v
        })
    }

    /// Moves every new (`!anchored`) item to the place in its column with the fewest crossings,
    /// nearest to where it is. Known items keep their relative order.
    pub fn insert_new(&mut self, anchored: &[bool], up: &[Vec<Adj>], down: &[Vec<Adj>]) {
        let work: usize = self
            .layers
            .iter()
            .map(|l| l.iter().filter(|&&i| !anchored[i]).count() * l.len())
            .sum();
        if work == 0 || work > INSERT_WORK {
            return;
        }
        for _ in 0..2 {
            for l in 0..self.layers.len() {
                let new: Vec<usize> = self.layers[l]
                    .iter()
                    .copied()
                    .filter(|&i| !anchored[i])
                    .collect();
                for f in new {
                    let from = self.pos[f];
                    self.layers[l].remove(from);
                    let mine = self.sides(f, up, down);
                    let pairs: Vec<(i64, i64)> = self.layers[l]
                        .iter()
                        .map(|&o| {
                            let other = self.sides(o, up, down);
                            (cross(&other, &mine), cross(&mine, &other))
                        })
                        .collect();
                    // cost of position p: those before p are above `f`, the rest below
                    let mut cost: i64 = pairs.iter().map(|p| p.1).sum();
                    let mut best = (cost, 0usize);
                    for (p, &(above, below)) in pairs.iter().enumerate() {
                        cost += above - below;
                        let at = p + 1;
                        if (cost, at.abs_diff(from)) < (best.0, best.1.abs_diff(from)) {
                            best = (cost, at);
                        }
                    }
                    self.layers[l].insert(best.1, f);
                    self.renumber(l);
                }
            }
        }
    }

    /// Swaps neighbouring items while that removes crossings, until at most `allowed` remain.
    pub fn transpose(&mut self, allowed: usize, up: &[Vec<Adj>], down: &[Vec<Adj>]) -> usize {
        let mut total = self.crossings(up);
        for _ in 0..8 {
            let before = total;
            for l in 0..self.layers.len() {
                for p in 1..self.layers[l].len() {
                    if total <= allowed {
                        return total;
                    }
                    let (a, b) = (self.layers[l][p - 1], self.layers[l][p]);
                    let (sa, sb) = (self.sides(a, up, down), self.sides(b, up, down));
                    let (now, swapped) = (cross(&sa, &sb), cross(&sb, &sa));
                    if swapped < now {
                        self.layers[l].swap(p - 1, p);
                        self.pos.swap(a, b);
                        total -= (now - swapped) as usize;
                    }
                }
            }
            if total == before {
                break;
            }
        }
        total
    }
}

/// Crossings between the wires of two items of one column when `above` is over `below`.
fn cross(above: &[Vec<usize>; 2], below: &[Vec<usize>; 2]) -> i64 {
    let mut n = 0;
    for side in 0..2 {
        let mut j = 0;
        for &a in &above[side] {
            while j < below[side].len() && below[side][j] < a {
                j += 1;
            }
            n += j as i64;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_count_matches_brute_force() {
        let mut s = 7u64;
        let mut rnd = move |n: usize| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            (s >> 33) as usize % n
        };
        for _ in 0..50 {
            let (na, nb) = (1 + rnd(6), 1 + rnd(6));
            let mut up: Vec<Vec<Adj>> = vec![vec![]; na + nb];
            let mut segs = vec![];
            for _ in 0..rnd(15) {
                let (a, b) = (rnd(na), rnd(nb));
                up[na + b].push((a, 0.0, 0.0, 1.0));
                segs.push((a, b));
            }
            let o = Order::new(vec![(0..na).collect(), (na..na + nb).collect()], na + nb);
            let brute = segs
                .iter()
                .flat_map(|x| segs.iter().map(move |y| (x, y)))
                .filter(|(x, y)| x.0 < y.0 && x.1 > y.1)
                .count();
            assert_eq!(o.crossings(&up), brute);
        }
    }
}
