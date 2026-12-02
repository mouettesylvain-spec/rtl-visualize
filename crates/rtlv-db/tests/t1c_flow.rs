use std::collections::BTreeSet;
use std::time::Instant;

use proptest::prelude::*;
use rtlv_db::*;

fn sl(net: u32, msb: u32, lsb: u32) -> NetSlice {
    NetSlice {
        net: NetId(net),
        msb,
        lsb,
    }
}

/// Module with `n` nets of width `w` (net 0 is input port `a`, last net output `y`),
/// and the given flow edges.
fn module(n: u32, w: u32, flows: &[(NetSlice, NetSlice, FlowKind)]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("m");
    b.set_source_hash(hash_source(b"m"));
    let t = b.scalar(w, false);
    for i in 0..n {
        let k = if i == 0 || i == n - 1 {
            NetKind::Port
        } else {
            NetKind::Wire
        };
        b.add_net(&format!("n{i}"), t, w, k, Loc::NONE);
    }
    b.add_port("a", PortDir::Input, t, NetId(0), Loc::NONE);
    b.add_port("y", PortDir::Output, t, NetId(n - 1), Loc::NONE);
    for (i, (s, d, k)) in flows.iter().enumerate() {
        b.add_flow(&[*s], &[*d], *k, i as u32);
    }
    b.build()
}

struct Fx {
    _dir: tempfile::TempDir,
    d: Design,
    top: HierPath,
}

fn open(db: &ModuleDb) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    db.write_to(module_file(dir.path(), &db.key())).unwrap();
    let index = dir.path().join("index.json");
    DesignIndex::new("t", &[("top", db.key())])
        .write_to(&index)
        .unwrap();
    let d = Design::open(&index).unwrap();
    let top = d.resolve("top").unwrap().hier;
    Fx { _dir: dir, d, top }
}

fn bits_of(t: &Trace, net: u32) -> Vec<(u32, u32)> {
    t.nets
        .iter()
        .find(|n| n.net == NetId(net))
        .map(|n| n.bits.clone())
        .unwrap_or_default()
}

#[test]
fn chain_of_three_assigns() {
    let f: Vec<_> = (0..3)
        .map(|i| (sl(i, 7, 0), sl(i + 1, 7, 0), FlowKind::Assign))
        .collect();
    let db = module(4, 8, &f);
    assert!(
        db.debug_dump()
            .contains("flow n0[7:0] -> n1[7:0] Assign #0")
    );
    let fx = open(&db);
    let t = fx.d.trace(&fx.top, NetId(0), None).unwrap();
    assert_eq!(bits_of(&t, 3), vec![(0, 7)]);
    // y is the root output port: it shows up as a load.
    assert!(
        t.loads
            .iter()
            .any(|e| matches!(e.kind, EndpointKind::RootPort(PortId(1))))
    );
}

#[test]
fn slice_level_mapping() {
    let db = module(
        2,
        8,
        &[
            (sl(0, 7, 4), sl(1, 3, 0), FlowKind::Assign),
            (sl(0, 3, 0), sl(1, 7, 4), FlowKind::Assign),
        ],
    );
    let fx = open(&db);
    let t = fx.d.trace(&fx.top, NetId(0), Some((5, 6))).unwrap();
    assert_eq!(bits_of(&t, 1), vec![(1, 2)]);
    let t = fx.d.trace(&fx.top, NetId(0), Some((0, 0))).unwrap();
    assert_eq!(bits_of(&t, 1), vec![(4, 4)]);
}

#[test]
fn width_mismatch_is_coarse() {
    let db = module(2, 8, &[(sl(0, 0, 0), sl(1, 7, 0), FlowKind::Assign)]);
    let fx = open(&db);
    let t = fx.d.trace(&fx.top, NetId(0), Some((0, 0))).unwrap();
    assert_eq!(bits_of(&t, 1), vec![(0, 7)]);
    let t = fx.d.trace(&fx.top, NetId(0), Some((1, 1))).unwrap();
    assert!(bits_of(&t, 1).is_empty());
}

#[test]
fn cycle_terminates() {
    let db = module(
        3,
        4,
        &[
            (sl(0, 3, 0), sl(1, 3, 0), FlowKind::Assign),
            (sl(1, 3, 0), sl(2, 3, 0), FlowKind::Assign),
            (sl(2, 3, 0), sl(1, 3, 0), FlowKind::ProcessComb),
            (sl(1, 3, 0), sl(1, 3, 0), FlowKind::Assign),
        ],
    );
    let fx = open(&db);
    let t = fx.d.trace(&fx.top, NetId(0), None).unwrap();
    assert_eq!(bits_of(&t, 2), vec![(0, 3)]);
}

#[test]
fn through_seq_option() {
    let db = module(
        3,
        4,
        &[
            (sl(0, 3, 0), sl(1, 3, 0), FlowKind::ProcessSeq),
            (sl(1, 3, 0), sl(2, 3, 0), FlowKind::Assign),
        ],
    );
    let fx = open(&db);
    let t = fx.d.trace(&fx.top, NetId(0), None).unwrap();
    assert_eq!(bits_of(&t, 2), vec![(0, 3)]);
    let opts = TraceOptions { through_seq: false };
    let t = fx.d.trace_with(&fx.top, NetId(0), None, opts).unwrap();
    assert!(bits_of(&t, 1).is_empty());
    assert!(t.loads.is_empty());
    assert!(TraceOptions::default().through_seq);
}

#[test]
fn flow_through_hierarchy() {
    // child: a -> (assign) -> y ; top: x -> child.a, child.y -> z
    let child = module(2, 4, &[(sl(0, 3, 0), sl(1, 3, 0), FlowKind::Assign)]);
    let mut b = ModuleDbBuilder::new("top");
    b.set_source_hash(hash_source(b"top"));
    let t = b.scalar(4, false);
    let x = b.add_net("x", t, 4, NetKind::Port, Loc::NONE);
    let z = b.add_net("z", t, 4, NetKind::Port, Loc::NONE);
    b.add_port("x", PortDir::Input, t, x, Loc::NONE);
    b.add_port("z", PortDir::Output, t, z, Loc::NONE);
    let u = b.add_instance(
        "u",
        ChildRef::Resolved {
            key: child.key(),
            interface_hash: child.interface_hash(),
        },
        &[],
        "",
        Loc::NONE,
    );
    b.connect(u, PortId(0), &[sl(0, 3, 0)]);
    b.connect(u, PortId(1), &[sl(1, 3, 0)]);
    let top = b.build();
    let dir = tempfile::tempdir().unwrap();
    child
        .write_to(module_file(dir.path(), &child.key()))
        .unwrap();
    top.write_to(module_file(dir.path(), &top.key())).unwrap();
    let index = dir.path().join("index.json");
    DesignIndex::new("t", &[("top", top.key())])
        .write_to(&index)
        .unwrap();
    let d = Design::open(&index).unwrap();
    let h = d.resolve("top").unwrap().hier;
    let tr = d.trace(&h, NetId(0), None).unwrap();
    assert!(
        tr.loads
            .iter()
            .any(|e| matches!(e.kind, EndpointKind::RootPort(PortId(1))))
    );
}

#[test]
fn v1_file_rejected() {
    let db = module(2, 4, &[]);
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("x.rtlvdb");
    db.write_to(&p).unwrap();
    let mut bytes = std::fs::read(&p).unwrap();
    bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
    std::fs::write(&p, bytes).unwrap();
    match ModuleDb::open(&p) {
        Err(DbError::SchemaMismatch { found, expected }) => {
            assert_eq!((found, expected), (1, SCHEMA_VERSION));
        }
        other => panic!("expected mismatch, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn big_write_open_fast() {
    let n = 100_000u32;
    let mut b = ModuleDbBuilder::new("big");
    b.set_source_hash(hash_source(b"big"));
    let t = b.scalar(8, false);
    for i in 0..1000 {
        b.add_net(&format!("n{i}"), t, 8, NetKind::Wire, Loc::NONE);
    }
    for i in 0..n {
        b.add_flow(
            &[sl(i % 1000, 7, 0)],
            &[sl((i * 7 + 1) % 1000, 7, 0)],
            FlowKind::Assign,
            i,
        );
    }
    let db = b.build();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("big.rtlvdb");
    let t0 = Instant::now();
    db.write_to(&p).unwrap();
    let back = ModuleDb::open(&p).unwrap();
    assert!(t0.elapsed().as_secs_f64() < 1.0, "{:?}", t0.elapsed());
    assert_eq!(back.flow_edges.len(), n as usize);
}

// ---- property tests ----

const W: u32 = 6;
const N: u32 = 5;

type RawFlow = (u32, u32, u32, u32, u32, u32, u8);

fn arb_flow() -> impl Strategy<Value = RawFlow> {
    (0..N, 0..N, 0..W, 0..W, 0..W, 0..W, 0u8..3)
}

fn to_flow(r: RawFlow) -> (NetSlice, NetSlice, FlowKind) {
    let (sn, dn, a, b, c, d, k) = r;
    let kind = [
        FlowKind::Assign,
        FlowKind::ProcessComb,
        FlowKind::ProcessSeq,
    ][k as usize];
    (sl(sn, a.max(b), a.min(b)), sl(dn, c.max(d), c.min(d)), kind)
}

fn reach(
    flows: &[(NetSlice, NetSlice, FlowKind)],
    start: (u32, u32),
    seq: bool,
) -> BTreeSet<(u32, u32)> {
    let mut seen = BTreeSet::new();
    let mut st = vec![start];
    while let Some((n, b)) = st.pop() {
        if !seen.insert((n, b)) {
            continue;
        }
        for (s, d, k) in flows {
            if *k == FlowKind::ProcessSeq && !seq {
                continue;
            }
            if s.net.0 != n || b < s.lsb || b > s.msb {
                continue;
            }
            if s.msb - s.lsb == d.msb - d.lsb {
                st.push((d.net.0, d.lsb + (b - s.lsb)));
            } else {
                for x in d.lsb..=d.msb {
                    st.push((d.net.0, x));
                }
            }
        }
    }
    seen
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn flow_matches_bruteforce(raw in prop::collection::vec(arb_flow(), 0..12), bit in 0..W, seq in any::<bool>()) {
        let flows: Vec<_> = raw.into_iter().map(to_flow).collect();
        let db = module(N, W, &flows);
        let fx = open(&db);
        let t = fx.d.trace_with(&fx.top, NetId(0), Some((bit, bit)), TraceOptions { through_seq: seq }).unwrap();
        let want = reach(&flows, (0, bit), seq);
        let mut got = BTreeSet::new();
        for n in &t.nets {
            for &(l, h) in &n.bits {
                for x in l..=h {
                    got.insert((n.net.0, x));
                }
            }
        }
        prop_assert_eq!(got, want);
    }

    #[test]
    fn roundtrip_with_flows(raw in prop::collection::vec(arb_flow(), 0..30)) {
        let flows: Vec<_> = raw.into_iter().map(to_flow).collect();
        let db = module(N, W, &flows);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.rtlvdb");
        db.write_to(&p).unwrap();
        let back = ModuleDb::open(&p).unwrap();
        prop_assert_eq!(&back, &db);
        prop_assert!(back.flow_edges.windows(2).all(|w| w[0].src.net <= w[1].src.net));
        prop_assert_eq!(back.flow_edges.len(), flows.len());
    }
}
