//! T21: order hints (layout stability across edits).
use proptest::prelude::*;
use rtlv_layout::*;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const IN: u32 = 0;
const OUT: u32 = 1;

fn node(id: u32, h: f32, nin: u32, nout: u32) -> NodeSpec {
    let mut n = NodeSpec::new(id, 60.0, h);
    let ports = |base: u32, c: u32| {
        (0..c)
            .map(|i| PortSpec {
                id: base + i,
                order_hint: i as i32,
            })
            .collect()
    };
    n.in_ports = ports(0, nin);
    n.out_ports = ports(100, nout);
    n
}

fn edge(id: u32, a: (u32, u32), b: (u32, u32)) -> EdgeSpec {
    EdgeSpec {
        id,
        from: (a.0, 100 + a.1),
        to: (b.0, b.1),
        weight: 1.0,
    }
}

struct Rnd(u64);
impl Rnd {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n.max(1)
    }
}

/// A module-like graph: two boundary nodes and `n` boxes, mostly forward wires between near
/// boxes, a few feedback wires, some boxes left apart.
fn module(r: &mut Rnd, n: usize) -> LayoutInput {
    let mut nodes = vec![node(IN, 80.0, 0, 4), node(OUT, 80.0, 4, 0)];
    nodes[0].kind = NodeKind::BoundaryIn;
    nodes[1].kind = NodeKind::BoundaryOut;
    for i in 0..n {
        nodes.push(node(2 + i as u32, 40.0 + r.next(40) as f32, 3, 3));
    }
    let mut edges = Vec::new();
    for i in 0..n {
        let me = 2 + i as u32;
        if r.next(8) == 0 {
            continue; // unconnected box
        }
        for _ in 0..1 + r.next(2) {
            let from = if i == 0 || r.next(5) == 0 {
                IN
            } else {
                me - 1 - r.next(i.min(5)) as u32
            };
            let k = edges.len() as u32;
            edges.push(edge(k, (from, r.next(3) as u32), (me, r.next(3) as u32)));
        }
        if r.next(6) == 0 {
            let k = edges.len() as u32;
            edges.push(edge(k, (me, r.next(3) as u32), (OUT, r.next(4) as u32)));
        }
        if r.next(10) == 0 && i > 2 {
            let k = edges.len() as u32;
            let back = me - 1 - r.next(3) as u32;
            edges.push(edge(k, (me, 0), (back, 2)));
        }
    }
    LayoutInput {
        nodes,
        edges,
        options: LayoutOptions::default(),
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Instance,
    Connection,
    Port,
}

/// `forward`: new wires run from a box to one drawn clearly right of it (data flows on as
/// before); otherwise both ends are random, so half of them force boxes to change columns.
fn apply(r: &mut Rnd, g: &LayoutInput, e: Edit, forward: bool) -> LayoutInput {
    let at = rects(&layout(g));
    let mut g = g.clone();
    let boxes = g.nodes.len() - 2;
    let pick = |r: &mut Rnd| 2 + r.next(boxes) as u32;
    let two = |r: &mut Rnd| {
        for _ in 0..1000 {
            let (a, b) = (pick(r), pick(r));
            if !forward || at[&a].x + at[&a].w < at[&b].x {
                return (a, b);
            }
        }
        (IN, OUT)
    };
    let k = g.edges.len() as u32;
    match e {
        // a box somewhere in the declaration order, wired to two others
        Edit::Instance => {
            let id = g.nodes.len() as u32;
            let (a, b) = two(r);
            let place = 2 + r.next(boxes + 1);
            g.nodes.insert(place, node(id, 50.0, 3, 3));
            g.edges.push(edge(k, (a, 1), (id, 0)));
            g.edges.push(edge(k + 1, (id, 0), (b, 1)));
        }
        Edit::Connection => {
            let (a, b) = two(r);
            let place = r.next(g.edges.len() + 1);
            g.edges.insert(place, edge(k, (a, 2), (b, 2)));
        }
        // a new module input: the boundary grows, and so does the box it feeds
        Edit::Port => {
            let to = pick(r);
            let p = g.nodes[0].out_ports.len() as u32;
            g.nodes[0].out_ports.push(PortSpec {
                id: 100 + p,
                order_hint: p as i32,
            });
            g.nodes[0].h += 20.0;
            let n = g.nodes.iter_mut().find(|n| n.id == to).unwrap();
            let q = n.in_ports.len() as u32;
            n.in_ports.push(PortSpec {
                id: q,
                order_hint: q as i32,
            });
            n.h += 20.0;
            g.edges.push(edge(k, (IN, p), (to, q)));
        }
    }
    g
}

fn rects(p: &Placed) -> BTreeMap<u32, Rect> {
    p.nodes.iter().map(|n| (n.id, n.rect)).collect()
}

#[derive(Clone, Copy, Debug, Default)]
struct Moves {
    /// Nodes in at least one reversed pair.
    nodes: usize,
    /// The same counting only pairs that were wired together (same connected part) before.
    wired_nodes: usize,
    /// Pairs reversed left/right, above/below, and top/bottom within one column both times.
    left_right: usize,
    up_down: usize,
    in_column: usize,
}

impl Moves {
    fn add(&mut self, o: Moves) {
        self.nodes += o.nodes;
        self.wired_nodes += o.wired_nodes;
        self.left_right += o.left_right;
        self.up_down += o.up_down;
        self.in_column += o.in_column;
    }
}

/// Nodes of both drawings whose clear left/right or above/below relation got reversed.
fn reordered(old: &Placed, part: &OrderHint, new: &Placed) -> Moves {
    let (a, b) = (rects(old), rects(new));
    let ids: Vec<u32> = a.keys().copied().filter(|k| b.contains_key(k)).collect();
    let left = |p: Rect, q: Rect| p.x + p.w <= q.x;
    let above = |p: Rect, q: Rect| p.y + p.h <= q.y;
    let column = |p: Rect, q: Rect| (p.x + p.w * 0.5 - q.x - q.w * 0.5).abs() < 0.5;
    let (mut hit, mut wired) = (BTreeSet::new(), BTreeSet::new());
    let mut m = Moves::default();
    for (i, x) in ids.iter().enumerate() {
        for y in &ids[i + 1..] {
            let (p, q, r, s) = (a[x], a[y], b[x], b[y]);
            let lr = (left(p, q) && left(s, r)) || (left(q, p) && left(r, s));
            let ud = (above(p, q) && above(s, r)) || (above(q, p) && above(r, s));
            m.left_right += lr as usize;
            m.up_down += ud as usize;
            m.in_column += (ud && column(p, q) && column(r, s)) as usize;
            if lr || ud {
                hit.extend([*x, *y]);
                if part.nodes[x].component == part.nodes[y].component {
                    wired.extend([*x, *y]);
                }
            }
        }
    }
    m.nodes = hit.len();
    m.wired_nodes = wired.len();
    m
}

/// Proper crossings of horizontal with vertical segments of wires from different ports.
fn crossings(g: &LayoutInput, p: &Placed) -> usize {
    let from: BTreeMap<u32, (u32, u32)> = g.edges.iter().map(|e| (e.id, e.from)).collect();
    let mut hs = Vec::new();
    let mut vs = Vec::new();
    for e in &p.edges {
        for w in e.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a.1 == b.1 {
                hs.push((from[&e.id], a.1, a.0.min(b.0), a.0.max(b.0)));
            } else {
                vs.push((from[&e.id], a.0, a.1.min(b.1), a.1.max(b.1)));
            }
        }
    }
    let mut found = BTreeSet::new();
    for h in &hs {
        for v in &vs {
            if h.0 != v.0 && v.1 > h.2 && v.1 < h.3 && h.1 > v.2 && h.1 < v.3 {
                found.insert((h.0, v.0, v.1.to_bits(), h.1.to_bits()));
            }
        }
    }
    found.len()
}

fn no_overlap(p: &Placed) {
    for (i, a) in p.nodes.iter().enumerate() {
        for b in &p.nodes[i + 1..] {
            let (r, q) = (a.rect, b.rect);
            assert!(
                !(r.x < q.x + q.w && q.x < r.x + r.w && r.y < q.y + q.h && q.y < r.y + r.h),
                "overlap {} {}",
                a.id,
                b.id
            );
        }
    }
    for e in &p.edges {
        for w in e.points.windows(2) {
            assert!(w[0].0 == w[1].0 || w[0].1 == w[1].1);
        }
    }
}

#[test]
fn without_a_usable_hint_nothing_changes() {
    let mut r = Rnd(3);
    for n in [1, 5, 20, 60] {
        let g = module(&mut r, n);
        let plain = layout(&g);
        let (a, own) = layout_hinted(&g, None);
        assert_eq!(a, plain);
        assert_eq!(layout_hinted(&g, Some(&OrderHint::default())).0, plain);
        let mut foreign = OrderHint::default();
        for (id, v) in &own.nodes {
            foreign.nodes.insert(id + 10_000, *v);
        }
        let (b, same) = layout_hinted(&g, Some(&foreign));
        assert_eq!(b, plain);
        assert_eq!(same, own);
        let mut nan = own.clone();
        nan.nodes.values_mut().for_each(|v| v.y = f32::NAN);
        assert_eq!(layout_hinted(&g, Some(&nan)).0, plain);
    }
}

#[test]
fn unchanged_graphs_reproduce_themselves() {
    let mut r = Rnd(11);
    for case in 0..200 {
        let g = module(&mut r, 3 + case % 40);
        let (a, h) = layout_hinted(&g, None);
        let (b, h2) = layout_hinted(&g, Some(&h));
        assert_eq!(a, b, "case {case}");
        assert_eq!(h, h2, "case {case}");
    }
}

#[test]
fn a_hinted_result_is_stable_too() {
    let mut r = Rnd(12);
    for case in 0..300 {
        let g = module(&mut r, 3 + case % 40);
        let h = layout_hinted(&g, None).1;
        let e = [Edit::Instance, Edit::Connection, Edit::Port][case % 3];
        let g1 = apply(&mut r, &g, e, false);
        let (a, h1) = layout_hinted(&g1, Some(&h));
        assert_eq!(a, layout_hinted(&g1, Some(&h)).0, "deterministic {case}");
        let b = layout_hinted(&g1, Some(&h1)).0;
        assert_eq!(a, b, "case {case} {e:?}");
    }
}

#[test]
fn new_nodes_go_next_to_their_neighbours() {
    // three separate rows i -> m -> o; a new source feeding the middle row's `o`
    let mut nodes: Vec<NodeSpec> = (0..11).map(|i| node(i, 30.0, 3, 3)).collect();
    nodes[0].kind = NodeKind::BoundaryIn;
    nodes[1].kind = NodeKind::BoundaryOut;
    let mut edges = Vec::new();
    for row in 0..3 {
        let a = 2 + row * 3;
        for (f, t) in [(IN, a), (a, a + 1), (a + 1, a + 2), (a + 2, OUT)] {
            edges.push(edge(edges.len() as u32, (f, 0), (t, 0)));
        }
    }
    let g = LayoutInput {
        nodes,
        edges,
        options: LayoutOptions::default(),
    };
    let (old, h) = layout_hinted(&g, None);
    let mut g1 = g.clone();
    g1.nodes.insert(2, node(50, 30.0, 3, 3));
    g1.edges.push(edge(90, (50, 0), (7, 1)));
    let new = layout_hinted(&g1, Some(&h)).0;
    no_overlap(&new);
    assert_eq!(reordered(&old, &h, &new).nodes, 0);
    let at = rects(&new);
    // one column left of what it feeds, between the neighbouring rows
    assert_eq!(at[&50].x, at[&6].x);
    assert!(
        at[&50].y > at[&3].y && at[&50].y < at[&9].y,
        "{:?}",
        at[&50]
    );
}

#[test]
fn a_new_back_connection_does_not_turn_the_drawing_around() {
    let g = LayoutInput {
        nodes: (2..7).map(|i| node(i, 30.0, 3, 3)).collect(),
        edges: (0..4)
            .map(|i| edge(i, (2 + i, 0), (3 + i, 0)))
            .collect::<Vec<_>>(),
        options: LayoutOptions::default(),
    };
    let (old, h) = layout_hinted(&g, None);
    // closes a loop, listed first: without the hint another wire is drawn backwards
    let mut g1 = g.clone();
    g1.edges.insert(0, edge(9, (5, 1), (3, 1)));
    g1.nodes.rotate_left(3);
    let new = layout_hinted(&g1, Some(&h)).0;
    assert_eq!(reordered(&old, &h, &new).nodes, 0);
    assert!(reordered(&old, &h, &layout(&g1)).nodes > 0);
}

#[test]
fn separate_parts_keep_their_places_when_one_grows() {
    let mut r = Rnd(5);
    let nodes = (2..14)
        .map(|i| node(i, 30.0 + r.next(40) as f32, 1, 1))
        .collect::<Vec<_>>();
    let g = LayoutInput {
        nodes,
        edges: vec![],
        options: LayoutOptions::default(),
    };
    let (old, h) = layout_hinted(&g, None);
    let mut g1 = g.clone();
    g1.nodes[7].h += 45.0;
    g1.nodes.push(node(40, 90.0, 1, 1));
    let new = layout_hinted(&g1, Some(&h)).0;
    no_overlap(&new);
    // reading order of the old parts is unchanged, the new one comes last
    let read = |p: &Placed| {
        let mut v: Vec<(i64, i64, u32)> = p
            .nodes
            .iter()
            .map(|n| (n.rect.y as i64, n.rect.x as i64, n.id))
            .collect();
        v.sort();
        v.into_iter().map(|v| v.2).collect::<Vec<_>>()
    };
    let mut want = read(&old);
    want.push(40);
    assert_eq!(read(&new), want);
    assert_ne!(read(&layout(&g1)), want);
}

#[test]
fn grid_fallback_keeps_the_cell_order() {
    let mut r = Rnd(8);
    let mut g = module(&mut r, 30);
    g.options.grid_fallback_threshold = 0;
    let (old, h) = layout_hinted(&g, None);
    assert!(old.fallback);
    assert_eq!(layout_hinted(&g, Some(&h)).0, old);
    g.nodes.insert(2, node(99, 40.0, 3, 3));
    let new = layout_hinted(&g, Some(&h)).0;
    let last = rects(&new)[&99];
    assert!(new.nodes.iter().all(|n| n.rect.y <= last.y));
}

/// Edit scenarios on 150 random modules each (8 to 40 boxes); prints the figures of the handoff.
#[test]
fn edit_scenarios_reorder_less_and_cross_little_more() {
    let mut seed = 0;
    for e in [Edit::Instance, Edit::Connection, Edit::Port] {
        for forward in [true, false] {
            if forward && matches!(e, Edit::Port) {
                continue;
            }
            seed += 100;
            let mut r = Rnd(seed);
            // [without, with]
            let (mut sum, mut cases, mut cross) = ([Moves::default(); 2], [0; 2], [0; 2]);
            let (mut existing, mut worst, mut over) = (0, 0i64, 0);
            for case in 0..150 {
                let g = module(&mut r, 8 + case % 33);
                let (old, h) = layout_hinted(&g, None);
                let g1 = apply(&mut r, &g, e, forward);
                let new = [layout(&g1), layout_hinted(&g1, Some(&h)).0];
                no_overlap(&new[1]);
                existing += g.nodes.len();
                let c = [crossings(&g1, &new[0]), crossings(&g1, &new[1])];
                for i in 0..2 {
                    let m = reordered(&old, &h, &new[i]);
                    sum[i].add(m);
                    cases[i] += (m.nodes > 0) as usize;
                    cross[i] += c[i];
                }
                worst = worst.max(c[1] as i64 - c[0] as i64);
                over += (c[1] > c[0] + 6.max(c[0] / 2)) as usize;
            }
            let kind = match (e, forward) {
                (Edit::Port, _) => "",
                (_, true) => " (forward)",
                (_, false) => " (any)",
            };
            eprintln!(
                "{e:?}{kind}: {existing} existing nodes\n  without {:?} cases {} crossings {}\n  \
                 with    {:?} cases {} crossings {} (worst case +{worst}, over bound {over})",
                sum[0], cases[0], cross[0], sum[1], cases[1], cross[1]
            );
            let part = if forward || matches!(e, Edit::Port) {
                3
            } else {
                2
            };
            assert!(sum[1].wired_nodes * part <= sum[0].wired_nodes * (part - 1));
            assert!(sum[1].up_down * 2 <= sum[0].up_down);
            assert!(sum[1].in_column * 3 <= sum[0].in_column);
            // routed crossings: at most 15 % more in total than without the hint, and in at
            // most 3 of 150 cases more than max(6, half) extra
            assert!(cross[1] * 100 <= cross[0] * 115, "{cross:?}");
            assert!(over <= 3, "{over}");
        }
    }
}

#[test]
fn hinted_layout_stays_within_time() {
    for (n, limit) in [(500, 400), (2000, 6000)] {
        let mut r = Rnd(n as u64);
        let g = module(&mut r, n);
        let (_, h) = layout_hinted(&g, None);
        let g1 = apply(&mut r, &g, Edit::Instance, false);
        let t = Instant::now();
        let plain = layout(&g1);
        let base = t.elapsed();
        let t = Instant::now();
        let p = layout_hinted(&g1, Some(&h)).0;
        let dt = t.elapsed();
        eprintln!("{n} boxes: without {base:?}, with hint {dt:?}");
        assert!(!p.fallback && !plain.fallback);
        // everything new to the hint but one column's worth: the work limits hold
        let few = OrderHint {
            nodes: h.nodes.iter().take(5).map(|(k, v)| (*k, *v)).collect(),
            ..Default::default()
        };
        let t = Instant::now();
        layout_hinted(&g1, Some(&few));
        let mostly_new = t.elapsed();
        eprintln!("{n} boxes: hint naming 5 of them {mostly_new:?}");
        if !cfg!(debug_assertions) {
            let limit = Duration::from_millis(limit);
            assert!(dt < limit && mostly_new < limit, "{dt:?} {mostly_new:?}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn any_hint_gives_a_valid_deterministic_layout(
        n in 1usize..30,
        edges in proptest::collection::vec((0u32..1000, 0u32..1000), 0..60),
        hints in proptest::collection::vec((0u32..40, 0u32..4, 0u32..50, -500f32..500.0), 0..40),
        wires in proptest::collection::vec((0u32..30, 0u32..8, -500f32..500.0), 0..20),
    ) {
        let g = LayoutInput {
            nodes: (0..n as u32).map(|i| node(i, 30.0, 3, 3)).collect(),
            edges: edges.iter().enumerate()
                .map(|(i, &(a, b))| edge(i as u32, (a % n as u32, a % 3), (b % n as u32, b % 3)))
                .collect(),
            options: LayoutOptions::default(),
        };
        let mut h = OrderHint::default();
        for (id, component, layer, y) in hints {
            let shelf = (layer % 3 > 0).then_some((layer % 3, component));
            h.nodes.insert(id, NodeOrder { component, layer, y, shelf });
        }
        for (id, k, y) in wires {
            h.wires.insert((id, 100 + id % 3, k), y);
        }
        let (p, next) = layout_hinted(&g, Some(&h));
        no_overlap(&p);
        prop_assert_eq!(p.edges.len(), g.edges.len());
        prop_assert_eq!(&p, &layout_hinted(&g, Some(&h)).0);
        prop_assert_eq!(next.nodes.len(), n);
    }
}
