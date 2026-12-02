//! Throwaway synthetic scene for the prototype: root -> ~8 -> ~8 -> ~20 leaves, grid placement,
//! ports on left/right edges, ~30% of ports grouped into bundles, orthogonal edges between siblings.
//! Production structure (`Scene`) only; the content generator itself is disposable.

use crate::lod::kind;
use crate::scene::{Align, EdgeInst, ItemKind, RectInst, Scene, TextRun, paint, style};
use crate::text::{self, Face};

#[derive(Clone, Debug)]
pub struct DemoConfig {
    /// Children per level: root children, level-1 children, level-2 leaves.
    pub fanout: [usize; 3],
}

impl DemoConfig {
    pub fn small() -> Self {
        Self { fanout: [3, 3, 6] }
    }
    /// ~8 x ~8 x ~20 as in the brief.
    pub fn standard() -> Self {
        Self { fanout: [8, 8, 20] }
    }
    /// Several hundred thousand instances.
    pub fn stress() -> Self {
        Self {
            fanout: [12, 12, 56],
        }
    }
}

impl Default for DemoConfig {
    fn default() -> Self {
        Self::standard()
    }
}

const LEAF: (f32, f32) = (120.0, 76.0);
const KINDS: [&str; 8] = ["alu", "reg", "fifo", "mux", "ctl", "dec", "mem", "pll"];

#[derive(Clone, Copy, Debug)]
struct Dim {
    w: f32,
    h: f32,
    header: f32,
    cols: usize,
    gx: f32,
    gy: f32,
    child_w: f32,
    child_h: f32,
}

impl Dim {
    fn new(n: usize, child: (f32, f32)) -> Dim {
        let cols = ((n as f32 * 1.6).sqrt().ceil() as usize).max(1);
        let rows = n.div_ceil(cols);
        let gx = 0.5 * child.0;
        let gy = 0.45 * child.1;
        let iw = cols as f32 * (child.0 + gx) + gx;
        let ih = rows as f32 * (child.1 + gy) + gy;
        let header = (0.1 * iw).max(20.0);
        Dim {
            w: iw,
            h: ih + header,
            header,
            cols,
            gx,
            gy,
            child_w: child.0,
            child_h: child.1,
        }
    }
    fn child_pos(&self, i: usize) -> (f32, f32) {
        let (c, r) = (i % self.cols, i / self.cols);
        (
            self.gx + c as f32 * (self.child_w + self.gx),
            self.header + self.gy + r as f32 * (self.child_h + self.gy),
        )
    }
}

struct Conn {
    a: usize,
    b: usize,
    n: usize,
    out_slot: usize,
    in_slot: usize,
}

struct Ctx<'a> {
    cfg: &'a DemoConfig,
    dims: [Dim; 3],
    counter: [usize; 4],
    conn_counter: usize,
}

pub fn build(cfg: &DemoConfig) -> Scene {
    let d2 = Dim::new(cfg.fanout[2], LEAF);
    let d1 = Dim::new(cfg.fanout[1], (d2.w, d2.h));
    let d0 = Dim::new(cfg.fanout[0], (d1.w, d1.h));
    let mut scene = Scene::new();
    let top = scene.add_module("top", None, 0, [0.0, 0.0, d0.w, d0.h]);
    let root = scene.add_module("root", Some(top), 1, [0.0, 0.0, d0.w, d0.h]);
    scene.modules[top].child_w = d0.w;
    let mut cx = Ctx {
        cfg,
        dims: [d0, d1, d2],
        counter: [0; 4],
        conn_counter: 0,
    };
    add_box_decor(&mut scene, root, top, 0.0, 0.0, d0.w, d0.h, d0.header);
    emit_container(&mut scene, &mut cx, 0, root);
    for m in 0..scene.modules.len() {
        if !scene.modules[m].children.is_empty() {
            let cs = scene.modules[m].children.clone();
            let mean = cs.iter().map(|c| scene.modules[*c].rect[2]).sum::<f32>() / cs.len() as f32;
            scene.modules[m].child_w = mean;
        }
    }
    scene.finish();
    scene
}

/// Box rect, name and param chip for module `m`, owned by container `owner`.
#[allow(clippy::too_many_arguments)]
fn add_box_decor(
    scene: &mut Scene,
    m: usize,
    owner: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    header: f32,
) {
    let layer = scene.modules[m].layer;
    let id = scene.modules[m].id;
    let name = scene.modules[m].name.clone();
    let radius = 0.05 * w.min(h);
    scene.push_rect(RectInst {
        rect: [x, y, w, h],
        radius,
        layer: layer as f32,
        kind: kind::BOX as f32,
        accent: ((layer as usize).saturating_sub(1) % 8) as f32,
        id: id.0,
        owner: owner as u32,
        param: header,
        ..Default::default()
    });
    // Param chip in the header, right side.
    let label = format!("W={}", 4 << (id.0 % 5));
    let csize = header * 0.34;
    let tw = text::measure(Face::Regular, csize, &label);
    let (cw, ch) = (tw + csize * 1.2, csize * 1.7);
    let cxp = x + w - cw - 0.04 * w;
    let cyp = y + (header - ch) * 0.5;
    let size = (header * 0.5).min(0.5 * w / text::measure(Face::Semibold, 1.0, &name).max(1.0));
    scene.push_text(TextRun {
        text: name,
        pos: [x + 0.04 * w, y + header * 0.5],
        size,
        face: Face::Semibold,
        max_w: (cxp - x - 0.06 * w).max(1.0),
        clip: [x, y, w, h],
        id: id.0,
        layer,
        owner: owner as u32,
        ..Default::default()
    });
    scene.push_rect(RectInst {
        rect: [cxp, cyp, cw, ch],
        radius: ch * 0.4,
        layer: layer as f32,
        kind: kind::CHIP as f32,
        accent: paint::TEXT_DIM as f32,
        id: id.0,
        owner: owner as u32,
        style: style::CHIP,
        ..Default::default()
    });
    scene.push_text(TextRun {
        text: label,
        pos: [cxp + cw * 0.5, cyp + ch * 0.5],
        size: csize,
        align: Align::Center,
        clip: [cxp, cyp, cw, ch],
        color: paint::TEXT_DIM,
        layer,
        kind: kind::CHIP_TEXT,
        owner: owner as u32,
        ..Default::default()
    });
}

fn emit_container(scene: &mut Scene, cx: &mut Ctx, level: usize, idx: usize) {
    let dim = cx.dims[level];
    let n = cx.cfg.fanout[level];
    let r = scene.modules[idx].rect;
    let layer = scene.modules[idx].layer + 1;
    let leaf_level = level == 2;
    let prefix = ["sub", "blk", "u_"][level];
    let mut kids = Vec::with_capacity(n);
    let mut boxes = Vec::with_capacity(n);
    for i in 0..n {
        let (dx, dy) = dim.child_pos(i);
        let c = cx.counter[level + 1];
        cx.counter[level + 1] += 1;
        let name = if leaf_level {
            format!("{prefix}{}{}", KINDS[c % KINDS.len()], c)
        } else {
            format!("{prefix}{c}")
        };
        let (w, h) = if leaf_level {
            LEAF
        } else {
            (cx.dims[level + 1].w, cx.dims[level + 1].h)
        };
        let rect = [r[0] + dx, r[1] + dy, w, h];
        let m = scene.add_module(&name, Some(idx), layer, rect);
        let header = if leaf_level {
            (0.1 * w).max(20.0)
        } else {
            cx.dims[level + 1].header
        };
        add_box_decor(scene, m, idx, rect[0], rect[1], w, h, header);
        kids.push(m);
        boxes.push((rect, header));
    }

    // Connections between siblings: right neighbour, below, and a sparse diagonal.
    let mut conns: Vec<Conn> = Vec::new();
    let mut out_n = vec![0usize; n];
    let mut in_n = vec![0usize; n];
    let mut add = |a: usize, b: usize, conns: &mut Vec<Conn>, cc: &mut usize| {
        let bundled = *cc % 10 == 4;
        *cc += 1;
        let k = if bundled { 3 + (*cc % 3) } else { 1 };
        conns.push(Conn {
            a,
            b,
            n: k,
            out_slot: out_n[a],
            in_slot: in_n[b],
        });
        out_n[a] += k;
        in_n[b] += k;
    };
    for i in 0..n {
        let col = i % dim.cols;
        if col + 1 < dim.cols && i + 1 < n {
            add(i, i + 1, &mut conns, &mut cx.conn_counter);
        }
        if i + dim.cols < n {
            add(i, i + dim.cols, &mut conns, &mut cx.conn_counter);
        }
        if i % 3 == 0 && col + 1 < dim.cols && i + dim.cols + 1 < n {
            add(i, i + dim.cols + 1, &mut conns, &mut cx.conn_counter);
        }
    }

    // Port geometry per child.
    let slot_y = |k: usize, total: usize| -> (f32, f32) {
        let (rect, header) = boxes[k];
        let margin = 0.05 * rect[3];
        let avail = rect[3] - header - 2.0 * margin;
        let pitch = avail / total.max(1) as f32;
        (rect[1] + header + margin + pitch * 0.5, pitch)
    };
    let port_size = |k: usize, total: usize| -> f32 {
        let (rect, _) = boxes[k];
        let (_, pitch) = slot_y(k, total);
        (pitch * 0.7).min(0.03 * rect[2].max(rect[3]))
    };
    let (mut out_port_id, mut in_port_id) = (vec![0usize; n], vec![0usize; n]);
    let sw = 0.012 * dim.child_w;
    let ow = idx as u32;
    let cl = layer as f32;
    let owner_accent = (layer as usize - 1) % 8;

    for (ci, c) in conns.iter().enumerate() {
        for (side, k, base, tot) in [
            (0usize, c.a, c.out_slot, out_n[c.a]),
            (1usize, c.b, c.in_slot, in_n[c.b]),
        ] {
            let (rect, _) = boxes[k];
            let ps = port_size(k, tot);
            let x = if side == 0 {
                rect[0] + rect[2]
            } else {
                rect[0]
            };
            if c.n > 1 {
                let y0 = slot_y(k, tot).0 + base as f32 * slot_y(k, tot).1;
                let y1 = y0 + (c.n - 1) as f32 * slot_y(k, tot).1;
                let pw = ps * 1.6;
                let bid = scene.new_item(ItemKind::Bundle, format!("bundle{ci}x{}", c.n), kids[k]);
                scene.push_rect(RectInst {
                    rect: [x - pw * 0.5, y0 - ps * 0.7, pw, (y1 - y0) + ps * 1.4],
                    radius: pw * 0.5,
                    layer: cl,
                    kind: kind::BUNDLE as f32,
                    accent: paint::bundle(ci as u32) as f32,
                    id: bid.0,
                    owner: ow,
                    style: style::SOCKET,
                    ..Default::default()
                });
                let (tx, align) = if side == 0 {
                    (x - pw * 4.0, Align::Right)
                } else {
                    (x + pw * 4.0, Align::Left)
                };
                scene.push_text(TextRun {
                    text: format!("\u{d7}{}", c.n),
                    pos: [tx, (y0 + y1) * 0.5],
                    size: ps * 1.2,
                    align,
                    color: paint::bundle(ci as u32),
                    id: bid.0,
                    layer,
                    kind: kind::BADGE_TEXT,
                    owner: ow,
                    ..Default::default()
                });
            }
            let counter = if side == 0 {
                &mut out_port_id[k]
            } else {
                &mut in_port_id[k]
            };
            for j in 0..c.n {
                let (yc, pitch) = slot_y(k, tot);
                let y = yc + (base + j) as f32 * pitch;
                let name = format!("{}{}", if side == 0 { "o" } else { "i" }, *counter);
                *counter += 1;
                let pid = scene.new_item(ItemKind::Port, name.clone(), kids[k]);
                scene.push_rect(RectInst {
                    rect: [x - ps * 0.5, y - ps * 0.5, ps, ps],
                    radius: ps * 0.5,
                    layer: cl,
                    kind: kind::PORT as f32,
                    accent: paint::accent(owner_accent as u32) as f32,
                    id: pid.0,
                    owner: ow,
                    style: style::PORT,
                    ..Default::default()
                });
                let (tx, align) = if side == 0 {
                    (x - ps * 0.9, Align::Right)
                } else {
                    (x + ps * 0.9, Align::Left)
                };
                scene.push_text(TextRun {
                    text: name,
                    pos: [tx, y],
                    size: ps * 1.1,
                    align,
                    color: paint::TEXT_DIM,
                    id: pid.0,
                    layer,
                    kind: kind::PORT_TEXT,
                    owner: ow,
                    ..Default::default()
                });
            }
        }
    }

    // Edges: one wire per connection, thick for bundles.
    for (ci, c) in conns.iter().enumerate() {
        let (ra, _) = boxes[c.a];
        let (rb, _) = boxes[c.b];
        let (ya0, pa) = slot_y(c.a, out_n[c.a]);
        let (yb0, pb) = slot_y(c.b, in_n[c.b]);
        let ya = ya0 + (c.out_slot as f32 + (c.n - 1) as f32 * 0.5) * pa;
        let yb = yb0 + (c.in_slot as f32 + (c.n - 1) as f32 * 0.5) * pb;
        let g = dim.gx * 0.3;
        let pts = route(ra[0] + ra[2], ya, rb[0], yb, &ra, &rb, g, dim.gy);
        let (eid, k, width, accent) = if c.n > 1 {
            let id = scene.new_item(ItemKind::BundleEdge, format!("bus{ci}x{}", c.n), idx);
            (id, kind::BUNDLE_EDGE, sw * 3.2, paint::bundle(ci as u32))
        } else {
            let id = scene.new_item(ItemKind::Edge, format!("w{ci}"), kids[c.a]);
            (id, kind::SIGNAL_EDGE, sw, 0)
        };
        scene.push_wire(
            &pts,
            g * 0.5,
            EdgeInst {
                width,
                layer: cl,
                kind: k as f32,
                accent: accent as f32,
                id: eid.0,
                owner: ow,
                ..Default::default()
            },
        );
    }

    if !leaf_level {
        for &k in &kids {
            emit_container(scene, cx, level + 1, k);
        }
    }
}

/// Orthogonal route from an output port (x1, y1) to an input port (x2, y2).
#[allow(clippy::too_many_arguments)]
fn route(
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    ra: &[f32; 4],
    rb: &[f32; 4],
    g: f32,
    gy: f32,
) -> Vec<(f32, f32)> {
    if x2 - x1 >= 2.0 * g {
        let xm = (x1 + x2) * 0.5;
        return vec![(x1, y1), (xm, y1), (xm, y2), (x2, y2)];
    }
    let (a_bot, b_top) = (ra[1] + ra[3], rb[1]);
    let yc = if b_top > a_bot {
        (a_bot + b_top) * 0.5
    } else {
        (ra[1] + ra[3]).max(rb[1] + rb[3]) + gy * 0.5
    };
    vec![
        (x1, y1),
        (x1 + g, y1),
        (x1 + g, yc),
        (x2 - g, yc),
        (x2 - g, y2),
        (x2, y2),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn hierarchy_has_four_levels_with_expected_counts() {
        let c = DemoConfig::standard();
        let s = build(&c);
        let root = s.root();
        assert_eq!(s.modules[root].children.len(), 8);
        let l1 = s.modules[root].children[0];
        assert_eq!(s.modules[l1].children.len(), 8);
        let l2 = s.modules[l1].children[0];
        assert_eq!(s.modules[l2].children.len(), 20);
        let leaf = s.modules[l2].children[0];
        assert!(s.modules[leaf].children.is_empty());
        assert_eq!(s.modules[leaf].layer, 4);
        assert_eq!(s.modules.len(), 2 + 8 + 64 + 8 * 8 * 20);
        assert!(
            s.modules
                .iter()
                .enumerate()
                .all(|(i, m)| m.parent.is_none_or(|p| p < i))
        );
    }

    #[test]
    fn children_lie_inside_parent() {
        let s = build(&DemoConfig::small());
        for m in s.modules.iter().skip(2) {
            let p = &s.modules[m.parent.unwrap()];
            assert!(m.rect[0] >= p.rect[0] && m.rect[1] >= p.rect[1]);
            assert!(m.rect[0] + m.rect[2] <= p.rect[0] + p.rect[2] + 1e-3);
            assert!(m.rect[1] + m.rect[3] <= p.rect[1] + p.rect[3] + 1e-3);
        }
    }

    #[test]
    fn siblings_do_not_overlap() {
        let s = build(&DemoConfig::small());
        for m in &s.modules {
            for (i, &a) in m.children.iter().enumerate() {
                for &b in &m.children[i + 1..] {
                    let (ra, rb) = (s.modules[a].rect, s.modules[b].rect);
                    let sep = ra[0] + ra[2] <= rb[0]
                        || rb[0] + rb[2] <= ra[0]
                        || ra[1] + ra[3] <= rb[1]
                        || rb[1] + rb[3] <= ra[1];
                    assert!(sep);
                }
            }
        }
    }

    #[test]
    fn about_thirty_percent_of_ports_are_bundled() {
        let s = build(&DemoConfig::standard());
        let ports = s.items.iter().filter(|i| i.kind == ItemKind::Port).count() as f32;
        let bundled: f32 = s
            .items
            .iter()
            .filter(|i| i.kind == ItemKind::Bundle)
            .map(|i| i.name.rsplit('x').next().unwrap().parse::<f32>().unwrap())
            .sum();
        let frac = bundled / ports;
        assert!((0.2..0.45).contains(&frac), "bundled fraction {frac}");
    }

    #[test]
    fn every_instance_has_valid_ids_and_owners() {
        let s = build(&DemoConfig::small());
        let mut ids = HashSet::new();
        for r in &s.rects {
            assert!(s.item(crate::scene::Id(r.id)).is_some());
            assert!((r.owner as usize) < s.modules.len());
            ids.insert(r.id);
        }
        for e in &s.edges {
            assert!(s.item(crate::scene::Id(e.id)).is_some());
        }
        assert!(ids.len() > 10);
        for g in &s.text_runs {
            assert!((g.owner as usize) < s.modules.len());
        }
    }

    #[test]
    fn edges_are_orthogonal() {
        let s = build(&DemoConfig::small());
        for e in s.edges.iter().filter(|e| e.shape != crate::scene::seg::ARC) {
            let (dx, dy) = ((e.p[0] - e.p[2]).abs(), (e.p[1] - e.p[3]).abs());
            assert!(dx < 1e-4 || dy < 1e-4);
        }
    }

    #[test]
    fn build_is_deterministic() {
        let a = build(&DemoConfig::small());
        let b = build(&DemoConfig::small());
        assert_eq!(a.rects, b.rects);
        assert_eq!(a.edges, b.edges);
        assert_eq!(a.text_runs, b.text_runs);
    }

    #[test]
    fn stress_scene_has_over_100k_instances() {
        let s = build(&DemoConfig::stress());
        assert!(s.instance_count() > 100_000, "{}", s.instance_count());
    }
}
