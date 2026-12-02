//! Grid-packing fallback for very large graphs or exceeded time budgets.
//! Edges are simple Z-shaped orthogonal routes and may cross nodes.

use crate::{Geometry, LayoutOptions, Model, self_loop_route, simplify};

pub(crate) fn layout(m: &Model, o: &LayoutOptions) -> Geometry {
    let n = m.nodes.len();
    let cols = ((n as f32).sqrt().ceil() as usize).max(1);
    let gap = o.node_gap.max(2.0 * o.min_layer_gap);
    let cell_w = m.nodes.iter().map(|x| x.w).fold(0.0, f32::max);
    let rows = n.div_ceil(cols);
    let mut row_h = vec![0.0f32; rows];
    for (i, nd) in m.nodes.iter().enumerate() {
        row_h[i / cols] = row_h[i / cols].max(nd.h);
    }
    let mut row_y = vec![0.0f32; rows];
    let mut acc = gap;
    for r in 0..rows {
        row_y[r] = acc;
        acc += row_h[r] + gap;
    }
    let pos: Vec<_> = (0..n)
        .map(|i| (gap + (i % cols) as f32 * (cell_w + gap), row_y[i / cols]))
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
    Geometry { pos, routes }
}
