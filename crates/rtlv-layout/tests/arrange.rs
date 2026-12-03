//! Manual arrangement (ADR-0008): pinned nodes keep their position, wires stay attached and
//! orthogonal and go around boxes; the rest of the layout is untouched.
use proptest::prelude::*;
use rtlv_layout::*;
use std::time::Instant;

fn input(n: u32, edges: &[(u32, u32)]) -> LayoutInput {
    LayoutInput {
        nodes: (0..n)
            .map(|i| {
                let mut s = NodeSpec::new(i, 100.0, 60.0);
                s.in_ports = vec![PortSpec {
                    id: 0,
                    order_hint: 0,
                }];
                s.out_ports = vec![PortSpec {
                    id: 1,
                    order_hint: 0,
                }];
                s
            })
            .collect(),
        edges: edges
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| EdgeSpec {
                id: i as u32,
                from: (a, 1),
                to: (b, 0),
                weight: 1.0,
            })
            .collect(),
        options: LayoutOptions {
            node_gap: 40.0,
            min_layer_gap: 80.0,
            ..LayoutOptions::default()
        },
    }
}

fn check_wires(inp: &LayoutInput, p: &Placed) {
    for e in &p.edges {
        let spec = &inp.edges[e.id as usize];
        let port = |n: u32, id: u32, is_input: bool| {
            let q = p
                .ports
                .iter()
                .find(|q| q.node == n && q.port == id && q.is_input == is_input)
                .unwrap();
            (q.x, q.y)
        };
        let (s, t) = (
            port(spec.from.0, spec.from.1, false),
            port(spec.to.0, spec.to.1, true),
        );
        let (a, b) = (e.points[0], *e.points.last().unwrap());
        assert!(
            (a.0 - s.0).abs() < 1e-2 && (a.1 - s.1).abs() < 1e-2,
            "edge {} leaves {a:?} not {s:?}",
            e.id
        );
        assert!(
            (b.0 - t.0).abs() < 1e-2 && (b.1 - t.1).abs() < 1e-2,
            "edge {} ends {b:?} not {t:?}",
            e.id
        );
        for w in e.points.windows(2) {
            assert!(
                w[0].0 == w[1].0 || w[0].1 == w[1].1,
                "edge {} not orthogonal: {:?}",
                e.id,
                e.points
            );
        }
    }
    // ports stay on their box
    for q in &p.ports {
        let r = p.nodes.iter().find(|n| n.id == q.node).unwrap().rect;
        let x = if q.is_input { r.x } else { r.x + r.w };
        assert!((q.x - x).abs() < 1e-2 && q.y >= r.y - 1e-2 && q.y <= r.y + r.h + 1e-2);
    }
}

fn through(pts: &[Point], r: Rect) -> bool {
    pts.windows(2).any(|s| {
        let (x0, x1) = (s[0].0.min(s[1].0), s[0].0.max(s[1].0));
        let (y0, y1) = (s[0].1.min(s[1].1), s[0].1.max(s[1].1));
        x1 > r.x + 0.1 && x0 < r.x + r.w - 0.1 && y1 > r.y + 0.1 && y0 < r.y + r.h - 0.1
    })
}

fn rect_of(p: &Placed, id: u32) -> Rect {
    p.nodes.iter().find(|n| n.id == id).unwrap().rect
}

#[test]
fn moved_node_keeps_its_position_and_wires_follow() {
    let inp = input(4, &[(0, 1), (1, 2), (0, 3), (3, 2)]);
    let base = layout(&inp);
    for target in [
        (400.0, 600.0),
        (-300.0, -200.0),
        (rect_of(&base, 1).x + 5.0, rect_of(&base, 1).y + 7.0),
    ] {
        let p = arrange(&inp, &base, &[(1, target)], &RouteOptions::default());
        let r = rect_of(&p, 1);
        assert_eq!((r.x, r.y), target);
        for id in [0, 2, 3] {
            assert_eq!(rect_of(&p, id), rect_of(&base, id));
        }
        check_wires(&inp, &p);
        for n in &p.nodes {
            let b = p.bounds;
            assert!(b.x <= n.rect.x && b.y <= n.rect.y);
            assert!(b.x + b.w >= n.rect.x + n.rect.w - 0.1);
        }
    }
}

#[test]
fn wires_go_around_boxes_forwards_and_backwards() {
    let inp = input(3, &[(0, 1), (1, 0)]);
    let base = layout(&inp);
    // box 2 dropped between 0 and 1, then 1 dragged left of 0 (the wire runs backwards)
    let (a, b) = (rect_of(&base, 0), rect_of(&base, 1));
    let mid = ((a.x + a.w + b.x) * 0.5 - 50.0 + 200.0, a.y);
    for moves in [
        vec![(1, (a.x + 800.0, a.y)), (2, (mid.0 + 100.0, mid.1 - 5.0))],
        vec![(1, (a.x - 500.0, a.y + 20.0)), (2, (a.x - 250.0, a.y))],
    ] {
        let p = arrange(&inp, &base, &moves, &RouteOptions::default());
        check_wires(&inp, &p);
        for e in &p.edges {
            for n in &p.nodes {
                assert!(
                    !through(&e.points, n.rect),
                    "edge {} crosses node {}: {:?}",
                    e.id,
                    n.id,
                    e.points
                );
            }
        }
    }
}

#[test]
fn untouched_wires_keep_their_route_and_no_move_is_identity() {
    let inp = input(6, &[(0, 1), (1, 2), (3, 4), (4, 5)]);
    let base = layout(&inp);
    assert_eq!(arrange(&inp, &base, &[], &RouteOptions::default()), base);
    let at = rect_of(&base, 0);
    let same = [(0, (at.x, at.y)), (99, (1.0, 1.0)), (1, (f32::NAN, 0.0))];
    assert_eq!(arrange(&inp, &base, &same, &RouteOptions::default()), base);
    let far = [(5, (3000.0, 3000.0))];
    let p = arrange(&inp, &base, &far, &RouteOptions::default());
    for k in 0..3 {
        assert_eq!(p.edges[k], base.edges[k]);
    }
    assert_ne!(p.edges[3], base.edges[3]);
    assert_eq!(p, arrange(&inp, &base, &far, &RouteOptions::default()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn random_moves_stay_attached(
        edges in prop::collection::vec((0u32..8, 0u32..8), 1..20),
        moves in prop::collection::vec((0u32..8, -800.0f32..800.0, -600.0f32..600.0), 1..6),
    ) {
        let inp = input(8, &edges);
        let base = layout(&inp);
        let fixed: Vec<(u32, Point)> = moves.iter().map(|m| (m.0, (m.1, m.2))).collect();
        let p = arrange(&inp, &base, &fixed, &RouteOptions::default());
        check_wires(&inp, &p);
    }
}

#[test]
fn reroute_time_budget() {
    // 60 boxes, 160 wires, one box dragged
    let edges: Vec<(u32, u32)> = (0..160u32)
        .map(|i| (i * 7 % 60, (i * 13 + 5) % 60))
        .collect();
    let inp = input(60, &edges);
    let base = layout(&inp);
    let r = rect_of(&base, 7);
    let t = Instant::now();
    for k in 0..20 {
        let at = (r.x + 13.0 * k as f32, r.y + 29.0 * k as f32);
        let p = arrange(&inp, &base, &[(7, at)], &RouteOptions::default());
        assert_eq!(rect_of(&p, 7).x, at.0);
    }
    let each = t.elapsed() / 20;
    eprintln!("arrange (60 boxes, 160 wires, 1 dragged): {each:?}");
    let limit = if cfg!(debug_assertions) { 200 } else { 16 };
    assert!(each.as_millis() < limit, "{each:?}");
}
