//! Grid-packing fallback for very large graphs or exceeded time budgets.
//! Edges are simple Z-shaped orthogonal routes and may cross nodes.

use crate::{Geometry, LayoutOptions, Model, NodeOrder, OrderHint, self_loop_route, simplify};

pub(crate) fn layout(m: &Model, o: &LayoutOptions) -> Geometry {
    let n = m.nodes.len();
    let cols = ((n as f32).sqrt().ceil() as usize).max(1);
    let gap = o.node_gap.max(2.0 * o.min_layer_gap);
    let cell_w = m.nodes.iter().map(|x| x.w).fold(0.0, f32::max);
    let rows = n.div_ceil(cols);
    // cell order: nodes the hint knows in their previous reading order, then the rest
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| match (m.prev[a], m.prev[b]) {
        (Some(x), Some(y)) => x
            .shelf
            .cmp(&y.shelf)
            .then(x.y.total_cmp(&y.y))
            .then(a.cmp(&b)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(&b),
    });
    let mut cell = vec![0usize; n];
    for (c, &i) in order.iter().enumerate() {
        cell[i] = c;
    }
    let mut row_h = vec![0.0f32; rows];
    for (i, nd) in m.nodes.iter().enumerate() {
        row_h[cell[i] / cols] = row_h[cell[i] / cols].max(nd.h);
    }
    let mut row_y = vec![0.0f32; rows];
    let mut acc = gap;
    for r in 0..rows {
        row_y[r] = acc;
        acc += row_h[r] + gap;
    }
    let pos: Vec<_> = cell
        .iter()
        .map(|&c| (gap + (c % cols) as f32 * (cell_w + gap), row_y[c / cols]))
        .collect();
    let routes = m
        .edges
        .iter()
        .map(|e| {
            let (ux, uy) = pos[e.u];
            let (vx, vy) = pos[e.v];
            if e.u == e.v {
                return self_loop_route(ux, uy, m.nodes[e.u].w, e.off_u, e.off_v, 0);
            }
            let (xs, ys) = (ux + m.nodes[e.u].w, uy + e.off_u);
            let yt = vy + e.off_v;
            let ym = (ys + yt) / 2.0;
            simplify(vec![
                (xs, ys),
                (xs + 6.0, ys),
                (xs + 6.0, ym),
                (vx - 6.0, ym),
                (vx - 6.0, yt),
                (vx, yt),
            ])
        })
        .collect();
    // the reading position of a cell: `shelf` is (row, column)
    let mut next = OrderHint::default();
    for (i, nd) in m.nodes.iter().enumerate() {
        let c = cell[i];
        next.nodes.entry(nd.id).or_insert(NodeOrder {
            component: 0,
            layer: (c % cols) as u32,
            y: pos[i].1 + nd.h * 0.5,
            shelf: Some(((c / cols) as u32, (c % cols) as u32)),
        });
    }
    Geometry {
        pos,
        routes,
        order: next,
    }
}
