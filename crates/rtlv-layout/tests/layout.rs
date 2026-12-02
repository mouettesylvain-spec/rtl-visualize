use proptest::prelude::*;
use rtlv_layout::*;
use std::time::{Duration, Instant};

fn node(id: u32, w: f32, h: f32, nin: u32, nout: u32) -> NodeSpec {
    let mut n = NodeSpec::new(id, w, h);
    n.in_ports = (0..nin)
        .map(|i| PortSpec {
            id: i,
            order_hint: i as i32,
        })
        .collect();
    n.out_ports = (0..nout)
        .map(|i| PortSpec {
            id: 100 + i,
            order_hint: i as i32,
        })
        .collect();
    n
}
fn edge(id: u32, a: u32, b: u32) -> EdgeSpec {
    EdgeSpec {
        id,
        from: (a, 100),
        to: (b, 0),
        weight: 1.0,
    }
}
fn simple(n: u32, edges: &[(u32, u32)]) -> LayoutInput {
    LayoutInput {
        nodes: (0..n).map(|i| node(i, 60.0, 30.0, 1, 1)).collect(),
        edges: edges
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| edge(i as u32, a, b))
            .collect(),
        options: LayoutOptions::default(),
    }
}

fn render(p: &Placed) -> String {
    let mut s = format!(
        "bounds {:.1} {:.1} {:.1} {:.1} fallback={}\n",
        p.bounds.x, p.bounds.y, p.bounds.w, p.bounds.h, p.fallback
    );
    for n in &p.nodes {
        s += &format!(
            "node {} @({:.1},{:.1}) {}x{}\n",
            n.id, n.rect.x, n.rect.y, n.rect.w, n.rect.h
        );
    }
    for e in &p.edges {
        let pts: Vec<String> = e
            .points
            .iter()
            .map(|q| format!("({:.1},{:.1})", q.0, q.1))
            .collect();
        s += &format!("edge {}: {}\n", e.id, pts.join(" "));
    }
    s
}

/// Checks all structural invariants; returns an error message on violation.
fn check(inp: &LayoutInput, p: &Placed) -> Result<(), String> {
    for (i, a) in p.nodes.iter().enumerate() {
        for b in &p.nodes[i + 1..] {
            let (r, q) = (a.rect, b.rect);
            if r.x < q.x + q.w && q.x < r.x + r.w && r.y < q.y + q.h && q.y < r.y + r.h {
                return Err(format!("overlap {} {}", a.id, b.id));
            }
        }
    }
    let port = |n: u32, pid: u32, inp_side: bool| {
        p.ports
            .iter()
            .find(|q| q.node == n && q.port == pid && q.is_input == inp_side)
    };
    for e in &inp.edges {
        if p.skipped_edges.contains(&e.id) {
            continue;
        }
        let pe = p
            .edges
            .iter()
            .find(|x| x.id == e.id)
            .ok_or("missing edge")?;
        let a = port(e.from.0, e.from.1, false).ok_or("no from port")?;
        let b = port(e.to.0, e.to.1, true).ok_or("no to port")?;
        let (f, l) = (pe.points[0], *pe.points.last().unwrap());
        if (f.0 - a.x).abs() > 1e-3
            || (f.1 - a.y).abs() > 1e-3
            || (l.0 - b.x).abs() > 1e-3
            || (l.1 - b.y).abs() > 1e-3
        {
            return Err(format!(
                "edge {} endpoints {:?} {:?} vs {:?} {:?}",
                e.id, f, l, a, b
            ));
        }
        for w in pe.points.windows(2) {
            if w[0].0 != w[1].0 && w[0].1 != w[1].1 {
                return Err(format!("edge {} not orthogonal {:?}", e.id, w));
            }
        }
    }
    // port order: top-to-bottom by (order_hint, id)
    for (n, spec) in p.nodes.iter().zip(&inp.nodes) {
        for (input_side, ports) in [(true, &spec.in_ports), (false, &spec.out_ports)] {
            let mut want: Vec<_> = ports.iter().map(|q| (q.order_hint, q.id)).collect();
            want.sort();
            want.dedup_by_key(|q| q.1);
            let got: Vec<u32> = {
                let mut v: Vec<_> = p
                    .ports
                    .iter()
                    .filter(|q| q.node == n.id && q.is_input == input_side)
                    .collect();
                v.sort_by(|a, b| a.y.total_cmp(&b.y));
                v.iter().map(|q| q.port).collect()
            };
            if got != want.iter().map(|q| q.1).collect::<Vec<_>>() {
                return Err(format!("port order node {}", n.id));
            }
            for q in p
                .ports
                .iter()
                .filter(|q| q.node == n.id && q.is_input == input_side)
            {
                if q.y < n.rect.y || q.y > n.rect.y + n.rect.h {
                    return Err("port outside node".into());
                }
            }
        }
    }
    for n in &p.nodes {
        let r = n.rect;
        let b = p.bounds;
        if r.x < b.x || r.y < b.y || r.x + r.w > b.x + b.w + 1e-3 || r.y + r.h > b.y + b.h + 1e-3 {
            return Err("node outside bounds".into());
        }
    }
    Ok(())
}

fn run(name: &str, inp: LayoutInput) {
    let p = layout(&inp);
    check(&inp, &p).unwrap();
    assert_eq!(p, layout(&inp));
    insta::assert_snapshot!(name, render(&p));
}

#[test]
fn golden_chain() {
    run("chain", simple(4, &[(0, 1), (1, 2), (2, 3)]));
}
#[test]
fn golden_diamond() {
    run("diamond", simple(4, &[(0, 1), (0, 2), (1, 3), (2, 3)]));
}
#[test]
fn golden_fanout() {
    run("fanout", simple(5, &[(0, 1), (0, 2), (0, 3), (0, 4)]));
}
#[test]
fn golden_cycle() {
    run("cycle", simple(3, &[(0, 1), (1, 2), (2, 0)]));
}
#[test]
fn golden_disconnected() {
    run("disconnected", simple(5, &[(0, 1), (2, 3)]));
}
#[test]
fn golden_self_loop() {
    run("self_loop", simple(2, &[(0, 0), (0, 1)]));
}
#[test]
fn golden_long_edge_and_boundary() {
    let mut inp = simple(5, &[(0, 1), (1, 2), (0, 2), (3, 0), (2, 4)]);
    inp.nodes[3].kind = NodeKind::BoundaryIn;
    inp.nodes[4].kind = NodeKind::BoundaryOut;
    inp.nodes[3].w = 10.0;
    inp.nodes[4].w = 10.0;
    run("long_edge_boundary", inp);
}

#[test]
fn layers_left_to_right() {
    let p = layout(&simple(3, &[(0, 1), (1, 2)]));
    assert!(p.nodes[0].rect.x < p.nodes[1].rect.x && p.nodes[1].rect.x < p.nodes[2].rect.x);
}

#[test]
fn boundary_pseudo_nodes_at_extremes() {
    let mut inp = simple(4, &[(0, 1), (1, 2), (2, 3), (3, 1)]);
    inp.nodes[0].kind = NodeKind::BoundaryIn;
    inp.nodes[3].kind = NodeKind::BoundaryOut;
    let p = layout(&inp);
    check(&inp, &p).unwrap();
    let xs: Vec<f32> = p.nodes.iter().map(|n| n.rect.x).collect();
    assert!(xs[0] < xs[1] && xs[3] > xs[2] && xs[3] > xs[1]);
}

#[test]
fn invalid_edges_skipped_and_empty() {
    let mut inp = simple(2, &[(0, 1)]);
    inp.edges.push(EdgeSpec {
        id: 9,
        from: (0, 100),
        to: (7, 0),
        weight: 1.0,
    });
    inp.edges.push(EdgeSpec {
        id: 10,
        from: (0, 5),
        to: (1, 0),
        weight: 1.0,
    });
    let p = layout(&inp);
    assert_eq!(p.skipped_edges, vec![9, 10]);
    assert_eq!(p.edges.len(), 1);
    assert_eq!(layout(&LayoutInput::default()), Placed::default());
}

#[test]
fn cache_memoizes() {
    let cache = LayoutCache::new();
    let inp = simple(3, &[(0, 1)]);
    let a = layout_cached(&cache, "k", &inp);
    let other = simple(10, &[]);
    let b = layout_cached(&cache, "k", &other);
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    assert_eq!(cache.len(), 1);
    let c = layout_cached(&cache, "k2", &other);
    assert_eq!(c.nodes.len(), 10);
}

fn random_input(
    n: usize,
    edges: &[(usize, usize, usize, usize)],
    sizes: &[(u8, u8)],
    ports: &[(u8, u8)],
) -> LayoutInput {
    let nodes = (0..n)
        .map(|i| {
            let (w, h) = sizes[i % sizes.len()];
            let (pi, po) = ports[i % ports.len()];
            node(
                i as u32,
                20.0 + w as f32,
                10.0 + h as f32,
                pi as u32 % 4,
                po as u32 % 4,
            )
        })
        .collect::<Vec<_>>();
    let edges = edges
        .iter()
        .enumerate()
        .map(|(i, &(a, b, pa, pb))| {
            let (a, b) = (a % n, b % n);
            let np_o = (nodes[a].out_ports.len()).max(1);
            let np_i = (nodes[b].in_ports.len()).max(1);
            EdgeSpec {
                id: i as u32,
                from: (a as u32, 100 + (pa % np_o) as u32),
                to: (b as u32, (pb % np_i) as u32),
                weight: 1.0,
            }
        })
        .collect();
    LayoutInput {
        nodes,
        edges,
        options: LayoutOptions::default(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn random_graphs(
        n in 1usize..40,
        edges in proptest::collection::vec((0usize..1000, 0usize..1000, 0usize..4, 0usize..4), 0..80),
        sizes in proptest::collection::vec((0u8..80, 0u8..60), 1..8),
        ports in proptest::collection::vec((0u8..5, 0u8..5), 1..8),
        kinds in proptest::collection::vec(0u8..4, 0..40),
    ) {
        let mut inp = random_input(n, &edges, &sizes, &ports);
        for (i, k) in kinds.iter().enumerate().take(n) {
            inp.nodes[i].kind = match k { 1 => NodeKind::BoundaryIn, 2 => NodeKind::BoundaryOut, _ => NodeKind::Normal };
        }
        let p = layout(&inp);
        prop_assert!(check(&inp, &p).is_ok(), "{:?}", check(&inp, &p));
        prop_assert_eq!(&p, &layout(&inp));
        prop_assert_eq!(p.edges.len() + p.skipped_edges.len(), inp.edges.len());
    }

    #[test]
    fn random_grid_fallback(n in 1usize..30, edges in proptest::collection::vec((0usize..1000, 0usize..1000, 0usize..4, 0usize..4), 0..50)) {
        let mut inp = random_input(n, &edges, &[(30, 20), (5, 50)], &[(2, 2)]);
        inp.options.grid_fallback_threshold = 0;
        let p = layout(&inp);
        prop_assert!(p.fallback);
        prop_assert!(check(&inp, &p).is_ok(), "{:?}", check(&inp, &p));
    }
}

/// Deterministic pseudo-random DAG-ish graph with `n` nodes and ~2n edges.
fn big(n: usize) -> LayoutInput {
    let mut s = 12345u64;
    let mut rnd = move || {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (s >> 33) as usize
    };
    let nodes = (0..n)
        .map(|i| {
            node(
                i as u32,
                80.0 + (rnd() % 40) as f32,
                30.0 + (rnd() % 30) as f32,
                2,
                2,
            )
        })
        .collect();
    let edges = (0..2 * n)
        .map(|i| {
            let a = rnd() % n;
            let b = (a + 1 + rnd() % 12).min(n - 1);
            EdgeSpec {
                id: i as u32,
                from: (a as u32, 100 + (rnd() % 2) as u32),
                to: (b as u32, (rnd() % 2) as u32),
                weight: 1.0,
            }
        })
        .collect();
    LayoutInput {
        nodes,
        edges,
        options: LayoutOptions::default(),
    }
}

#[test]
fn perf_500_nodes() {
    let inp = big(500);
    let t = Instant::now();
    let p = layout(&inp);
    let dt = t.elapsed();
    eprintln!("500 nodes: {dt:?}");
    assert!(!p.fallback);
    check(&inp, &p).unwrap();
    if !cfg!(debug_assertions) {
        assert!(dt < Duration::from_millis(200), "{dt:?}");
    }
}

#[test]
fn perf_2000_nodes() {
    let inp = big(2000);
    let t = Instant::now();
    let p = layout(&inp);
    let dt = t.elapsed();
    eprintln!("2000 nodes: {dt:?}");
    assert!(!p.fallback);
    check(&inp, &p).unwrap();
    if !cfg!(debug_assertions) {
        assert!(dt < Duration::from_secs(3), "{dt:?}");
    }
}

#[test]
fn fallback_over_threshold_and_budget() {
    let mut inp = big(300);
    inp.options.grid_fallback_threshold = 100;
    let p = layout(&inp);
    assert!(p.fallback);
    check(&inp, &p).unwrap();
    assert_eq!(p, layout(&inp));

    let mut inp = big(2000);
    inp.options.time_budget = Some(Duration::ZERO);
    let p = layout(&inp);
    assert!(p.fallback);
    check(&inp, &p).unwrap();
}

#[test]
fn explicit_port_positions_are_honoured() {
    let mut inp = simple(2, &[(0, 1)]);
    inp.nodes[0].port_y = vec![(100, false, 25.0)];
    inp.nodes[1].port_y = vec![(0, true, 5.0)];
    let p = layout(&inp);
    check(&inp, &p).unwrap();
    for q in &p.ports {
        let r = p.nodes[q.node as usize].rect;
        if q.node == 0 && !q.is_input {
            assert_eq!(q.y - r.y, 25.0);
        }
        if q.node == 1 && q.is_input {
            assert_eq!(q.y - r.y, 5.0);
        }
    }
    // the nodes are shifted so that the connected ports are level: one straight segment
    assert_eq!(p.edges[0].points.len(), 2, "{:?}", p.edges[0].points);
}

#[test]
fn label_gaps_keep_tracks_clear_of_both_wire_ends() {
    let mut inp = simple(4, &[(0, 1), (0, 2), (0, 3)]);
    inp.nodes[0].label_gap = 90.0;
    for i in 1..4 {
        inp.nodes[i].label_gap_in = 70.0;
    }
    let p = layout(&inp);
    check(&inp, &p).unwrap();
    for e in &p.edges {
        let n = e.points.len();
        if n > 2 {
            assert!(e.points[1].0 - e.points[0].0 >= 90.0, "{:?}", e.points);
            assert!(
                e.points[n - 1].0 - e.points[n - 2].0 >= 70.0,
                "{:?}",
                e.points
            );
        }
    }
}

#[test]
fn edges_from_one_port_share_their_trunk() {
    let inp = simple(5, &[(0, 1), (0, 2), (0, 3), (0, 4)]);
    let p = layout(&inp);
    let xs: std::collections::BTreeSet<u32> = p
        .edges
        .iter()
        .filter(|e| e.points.len() > 2)
        .map(|e| e.points[1].0.to_bits())
        .collect();
    assert_eq!(xs.len(), 1, "one vertical trunk for the fan-out");
}

#[test]
fn boundary_components_stay_at_the_edges() {
    // inputs wired to node 0, unconnected outputs, one loose node
    let mut inp = simple(2, &[]);
    let mut bi = node(10, 20.0, 30.0, 0, 1);
    bi.kind = NodeKind::BoundaryIn;
    let mut bo = node(11, 20.0, 30.0, 1, 0);
    bo.kind = NodeKind::BoundaryOut;
    inp.nodes.extend([bo, bi]);
    inp.edges = vec![edge(0, 10, 0)];
    let p = layout(&inp);
    check(&inp, &p).unwrap();
    let r = |id: u32| p.nodes.iter().find(|n| n.id == id).unwrap().rect;
    for id in [0, 1] {
        assert!(r(10).x + r(10).w <= r(id).x);
        assert!(r(id).x + r(id).w <= r(11).x);
    }
}

#[test]
fn label_space_separates_neighbouring_components() {
    let mut inp = simple(2, &[]);
    inp.nodes[0].label_gap = 80.0;
    inp.nodes[1].label_gap_in = 90.0;
    let p = layout(&inp);
    let (a, b) = (p.nodes[0].rect, p.nodes[1].rect);
    if a.y < b.y + b.h && b.y < a.y + a.h {
        assert!(b.x - (a.x + a.w) >= 170.0, "{a:?} {b:?}");
    }
    assert!(b.x >= 90.0 || a.y != b.y);
}
