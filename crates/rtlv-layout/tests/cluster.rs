//! Clusters (ADR-0015 expanded instance groups): members on a fixed grid inside a frame, wires
//! entering at the frame edge.
use rtlv_layout::*;

fn node(id: u32, w: f32, h: f32) -> NodeSpec {
    let mut n = NodeSpec::new(id, w, h);
    n.in_ports = vec![PortSpec {
        id: 0,
        order_hint: 0,
    }];
    n.out_ports = vec![PortSpec {
        id: 1,
        order_hint: 0,
    }];
    n
}

fn edge(id: u32, a: u32, b: u32) -> EdgeSpec {
    EdgeSpec {
        id,
        from: (a, 1),
        to: (b, 0),
        weight: 1.0,
    }
}

/// Source 0 feeding members 1..=n (a cluster) and a sink n+1 fed by every member; member 1
/// also feeds member 2 (an internal wire).
fn input(n: u32) -> (LayoutInput, Cluster) {
    let mut nodes = vec![node(0, 80.0, 40.0)];
    let mut edges = Vec::new();
    for k in 1..=n {
        nodes.push(node(
            k,
            100.0 + (k % 3) as f32 * 10.0,
            50.0 + (k % 2) as f32 * 8.0,
        ));
        edges.push(edge(edges.len() as u32, 0, k));
        edges.push(edge(edges.len() as u32, k, n + 1));
    }
    nodes.push(node(n + 1, 80.0, 40.0));
    edges.push(edge(edges.len() as u32, 1, 2));
    let c = Cluster {
        id: 1000,
        members: (1..=n).collect(),
        columns: 0,
        header: 40.0,
        pad: 20.0,
        gap: (40.0, 26.0),
    };
    (
        LayoutInput {
            nodes,
            edges,
            options: LayoutOptions::default(),
        },
        c,
    )
}

fn rect(p: &Placed, id: u32) -> Rect {
    p.nodes.iter().find(|n| n.id == id).unwrap().rect
}

fn inside(r: &Rect, f: &Rect) -> bool {
    r.x >= f.x && r.y >= f.y && r.x + r.w <= f.x + f.w && r.y + r.h <= f.y + f.h
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

#[test]
fn default_columns_are_about_the_square_root() {
    assert_eq!(Cluster::default_columns(1), 1);
    assert_eq!(Cluster::default_columns(4), 2);
    assert_eq!(Cluster::default_columns(5), 3);
    assert_eq!(Cluster::default_columns(110), 11);
}

#[test]
fn members_fill_a_grid_inside_the_frame_in_reading_order() {
    let (inp, c) = input(10);
    let out = layout_clustered(&inp, std::slice::from_ref(&c), None);
    let f = out.frames[0];
    assert!(f.w > 0.0 && f.h > 0.0);
    let cols = 4;
    for k in 1..=10u32 {
        let r = rect(&out.placed, k);
        assert!(inside(&r, &f), "member {k} {r:?} outside frame {f:?}");
        let (row, col) = ((k - 1) / cols, (k - 1) % cols);
        if col > 0 {
            let left = rect(&out.placed, k - 1);
            assert!(r.x > left.x + left.w, "column order at {k}");
            assert_eq!(r.y, left.y, "same row at {k}");
        }
        if row > 0 {
            let up = rect(&out.placed, k - cols);
            assert!(r.y >= up.y + up.h, "row order at {k}");
            assert_eq!(r.x, up.x, "same column at {k}");
        }
        assert!(r.y >= f.y + c.header, "below the header");
    }
    // the outside nodes keep clear of the frame; nothing overlaps
    for id in [0, 11] {
        assert!(!overlap(&rect(&out.placed, id), &f));
    }
    for a in &out.placed.nodes {
        for b in &out.placed.nodes {
            if a.id < b.id {
                assert!(!overlap(&a.rect, &b.rect), "{} overlaps {}", a.id, b.id);
            }
        }
    }
    assert_eq!(out.placed.nodes.len(), inp.nodes.len());
    assert!(inside(&f, &out.placed.bounds));
}

#[test]
fn wires_are_orthogonal_end_on_ports_and_cross_the_frame_edge() {
    let (inp, c) = input(10);
    let out = layout_clustered(&inp, std::slice::from_ref(&c), None);
    let f = out.frames[0];
    let port = |n: u32, p: u32| {
        let q = out
            .placed
            .ports
            .iter()
            .find(|q| q.node == n && q.port == p)
            .unwrap();
        (q.x, q.y)
    };
    assert_eq!(out.placed.edges.len(), inp.edges.len());
    for (e, spec) in out.placed.edges.iter().zip(&inp.edges) {
        assert_eq!(e.id, spec.id);
        let pts = &e.points;
        for s in pts.windows(2) {
            assert!(
                (s[0].0 - s[1].0).abs() < 1e-3 || (s[0].1 - s[1].1).abs() < 1e-3,
                "edge {} not orthogonal: {pts:?}",
                e.id
            );
        }
        let (a, b) = (port(spec.from.0, spec.from.1), port(spec.to.0, spec.to.1));
        let near =
            |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).abs() < 0.5 && (p.1 - q.1).abs() < 0.5;
        assert!(near(pts[0], a), "edge {} starts off its port", e.id);
        assert!(
            near(*pts.last().unwrap(), b),
            "edge {} ends off its port",
            e.id
        );
        // a wire from outside into a member passes the frame's left edge
        if spec.from.0 == 0 {
            let crosses = pts
                .windows(2)
                .any(|s| s[0].0.min(s[1].0) <= f.x + 0.5 && s[0].0.max(s[1].0) >= f.x - 0.5);
            assert!(crosses, "edge {} entry", e.id);
        }
        // inside the frame no wire runs through a member box
        for m in 1..=10u32 {
            if m == spec.from.0 || m == spec.to.0 {
                continue;
            }
            let r = rect(&out.placed, m);
            for s in pts.windows(2) {
                let (x0, x1) = (s[0].0.min(s[1].0), s[0].0.max(s[1].0));
                let (y0, y1) = (s[0].1.min(s[1].1), s[0].1.max(s[1].1));
                let hit = x1 > r.x + 0.5
                    && x0 < r.x + r.w - 0.5
                    && y1 > r.y + 0.5
                    && y0 < r.y + r.h - 0.5;
                assert!(!hit, "edge {} crosses member {m}", e.id);
            }
        }
    }
}

#[test]
fn deterministic_and_plain_without_clusters() {
    let (inp, c) = input(12);
    let a = layout_clustered(&inp, std::slice::from_ref(&c), None);
    let b = layout_clustered(&inp, std::slice::from_ref(&c), None);
    assert_eq!(a, b);
    let plain = layout_clustered(&inp, &[], None);
    assert_eq!(plain.placed, layout(&inp));
    assert!(plain.frames.is_empty());
    // its own hint reproduces it
    let c2 = layout_clustered(&inp, std::slice::from_ref(&c), Some(&a.order));
    assert_eq!(c2.placed, a.placed);
}

#[test]
fn bad_members_are_ignored() {
    let (inp, mut c) = input(4);
    c.members.push(77);
    c.members.push(1);
    let out = layout_clustered(
        &inp,
        &[
            c.clone(),
            Cluster {
                id: 1001,
                members: vec![2, 99],
                ..c
            },
        ],
        None,
    );
    assert_eq!(out.frames.len(), 2);
    assert_eq!(out.frames[1], Rect::default(), "member 2 already taken");
    assert_eq!(out.placed.nodes.len(), inp.nodes.len());
}

/// Source 0 feeding `n` boxes `h` tall, all feeding one sink.
fn fanout(n: u32, h: f32) -> LayoutInput {
    let mut nodes = vec![node(0, 80.0, 40.0)];
    let mut edges = Vec::new();
    for k in 1..=n {
        nodes.push(node(k, 120.0, h));
        edges.push(edge(edges.len() as u32, 0, k));
        edges.push(edge(edges.len() as u32, k, n + 1));
    }
    nodes.push(node(n + 1, 80.0, 40.0));
    LayoutInput {
        nodes,
        edges,
        options: LayoutOptions::default(),
    }
}

#[test]
fn a_very_tall_layer_wraps_into_columns() {
    let inp = fanout(40, 100.0);
    let p = layout(&inp);
    let xs: std::collections::BTreeSet<i64> =
        (1..=40).map(|k| rect(&p, k).x.round() as i64).collect();
    assert!(xs.len() >= 2, "wrapped into columns: {xs:?}");
    assert!(
        p.bounds.h < 2500.0 && p.bounds.h < p.bounds.w * 2.0,
        "{:?}",
        p.bounds
    );
    for a in &p.nodes {
        for b in &p.nodes {
            if a.id < b.id {
                assert!(!overlap(&a.rect, &b.rect), "{} overlaps {}", a.id, b.id);
            }
        }
    }
    // the source stays left of every box, the sink right
    let (s, t) = (rect(&p, 0), rect(&p, 41));
    assert!((1..=40).all(|k| rect(&p, k).x > s.x + s.w && rect(&p, k).x + 120.0 < t.x));
    assert_eq!(layout(&inp), p, "deterministic");
    // an ordinary fan-out stays one column
    let small = layout(&fanout(8, 60.0));
    let xs: std::collections::BTreeSet<i64> =
        (1..=8).map(|k| rect(&small, k).x.round() as i64).collect();
    assert_eq!(xs.len(), 1);
}
