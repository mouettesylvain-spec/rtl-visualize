use proptest::prelude::*;
use rtlv_db::{
    ChildRef, DriverKind, InstId, Loc, ModuleDb, ModuleDbBuilder, NetId, NetKind, NetSlice, PortDir,
};
use rtlv_heur::*;
use std::collections::BTreeSet;

fn child() -> ChildRef {
    ChildRef::Unresolved {
        def_name: rtlv_db::StrId(0),
    }
}

/// Mimics mini_riscv top: fetch -> decode -> exec -> mem pipeline plus clk/rst.
fn mini_riscv() -> ModuleDb {
    let mut b = ModuleDbBuilder::new("rv_core");
    let t = b.scalar(1, false);
    let clk = b.add_net("clk", t, 1, NetKind::Port, Loc::NONE);
    let rst = b.add_net("rst_n", t, 1, NetKind::Port, Loc::NONE);
    let p = b.add_port("p", PortDir::Input, t, clk, Loc::NONE);
    let stages = ["fetch", "decode", "exec", "mem"];
    let insts: Vec<InstId> = stages
        .iter()
        .map(|s| b.add_instance(s, child(), &[], "", Loc::NONE))
        .collect();
    for &i in &insts {
        for n in [clk, rst] {
            b.connect(
                i,
                p,
                &[NetSlice {
                    net: n,
                    msb: 0,
                    lsb: 0,
                }],
            );
        }
    }
    // stage i -> stage i+1 with 3 nets each (instr, valid, pc)
    for k in 0..3 {
        for w in 0..3 {
            let n = b.add_net(&format!("s{k}_sig{w}"), t, 1, NetKind::Wire, Loc::NONE);
            b.add_driver(n, DriverKind::InstanceOutput, insts[k].0, 0, 0);
            b.connect(
                insts[k],
                p,
                &[NetSlice {
                    net: n,
                    msb: 0,
                    lsb: 0,
                }],
            );
            b.connect(
                insts[k + 1],
                p,
                &[NetSlice {
                    net: n,
                    msb: 0,
                    lsb: 0,
                }],
            );
        }
    }
    b.build()
}

#[test]
fn clk_rst_detected_and_edges_merged() {
    let db = mini_riscv();
    let g = find_global_nets(&db, &GlobalOptions::default());
    assert_eq!(g, vec![NetId(0), NetId(1)]);
    let e = merge_parallel_edges(&db);
    assert_eq!(e.len(), 3);
    for (k, ed) in e.iter().enumerate() {
        assert_eq!(
            (ed.a, ed.b, ed.count),
            (InstId(k as u32), InstId(k as u32 + 1), 3)
        );
        assert_eq!(ed.nets.len(), 3);
    }
    insta::assert_debug_snapshot!(e);
}

#[test]
fn k_boundary() {
    let db = mini_riscv();
    // clk fans out to 4 instances: K=4 not global by fanout, K=3 is.
    let o = |k| GlobalOptions {
        k,
        name_regexes: vec![],
    };
    assert!(find_global_nets(&db, &o(4)).is_empty());
    assert_eq!(find_global_nets(&db, &o(3)), vec![NetId(0), NetId(1)]);
}

#[test]
fn regex_patterns() {
    let mut b = ModuleDbBuilder::new("m");
    let t = b.scalar(1, false);
    for n in [
        "clk",
        "core_clk_i",
        "rst_n",
        "arst",
        "reset",
        "scan_en",
        "first",
        "data",
        "clkdiv_x",
    ] {
        b.add_net(n, t, 1, NetKind::Wire, Loc::NONE);
    }
    let db = b.build();
    let g: Vec<&str> = find_global_nets(&db, &GlobalOptions::default())
        .iter()
        .map(|n| db.string(db.nets[n.idx()].name))
        .collect();
    assert_eq!(
        g,
        ["clk", "core_clk_i", "rst_n", "arst", "reset", "scan_en"]
    );
    let bad = GlobalOptions {
        k: 1,
        name_regexes: vec!["(".into(), "^data$".into()],
    };
    assert!(try_find_global_nets(&db, &bad).is_err());
    assert_eq!(find_global_nets(&db, &bad).len(), 1);
}

#[test]
fn hidden_nets_restorable() {
    let db = mini_riscv();
    let g = find_global_nets(&db, &GlobalOptions::default());
    let r = rails(&db, &g);
    assert_eq!(r.len(), 2);
    for rail in &r {
        assert_eq!(rail.insts, vec![InstId(0), InstId(1), InstId(2), InstId(3)]);
    }
}

#[test]
fn pass_through() {
    let mut b = ModuleDbBuilder::new("m");
    let t = b.scalar(1, false);
    let a = b.add_net("a", t, 1, NetKind::Wire, Loc::NONE);
    let w1 = b.add_net("w1", t, 1, NetKind::Wire, Loc::NONE);
    let w2 = b.add_net("w2", t, 1, NetKind::Wire, Loc::NONE);
    let r = b.add_net("r", t, 1, NetKind::Reg, Loc::NONE);
    let w3 = b.add_net("w3", t, 1, NetKind::Wire, Loc::NONE);
    b.add_driver(w1, DriverKind::Assign, 0, 0, 0);
    b.add_driver(w2, DriverKind::Assign, 1, 0, 0);
    b.add_driver(r, DriverKind::Assign, 2, 0, 0);
    b.add_driver(w3, DriverKind::Process, 3, 0, 0);
    let db = b.build();
    let f = |dst, src| Forward { dst, src };
    let c = pass_through_chains(&db, &[f(w2, w1), f(w1, a), f(r, a), f(w3, a)]);
    assert_eq!(
        c,
        vec![PassChain {
            rep: a,
            members: vec![w1, w2]
        }]
    );
    // cycle -> nothing collapsed
    assert!(pass_through_chains(&db, &[f(w1, w2), f(w2, w1)]).is_empty());
}

#[test]
fn perf_10k_instances() {
    let mut b = ModuleDbBuilder::new("big");
    let t = b.scalar(1, false);
    let clk = b.add_net("clk", t, 1, NetKind::Port, Loc::NONE);
    let p = b.add_port("p", PortDir::Input, t, clk, Loc::NONE);
    let mut prev = None;
    for i in 0..10_000u32 {
        let inst = b.add_instance(&format!("u{i}"), child(), &[], "", Loc::NONE);
        let n = b.add_net(&format!("n{i}"), t, 1, NetKind::Wire, Loc::NONE);
        b.add_driver(n, DriverKind::InstanceOutput, inst.0, 0, 0);
        let s = |net| {
            [NetSlice {
                net,
                msb: 0,
                lsb: 0,
            }]
        };
        b.connect(inst, p, &s(clk));
        b.connect(inst, p, &s(n));
        if let Some(pn) = prev {
            b.connect(inst, p, &s(pn));
        }
        prev = Some(n);
    }
    let db = b.build();
    let start = std::time::Instant::now();
    let g = find_global_nets(&db, &GlobalOptions::default());
    let e = merge_parallel_edges(&db);
    let el = start.elapsed();
    assert_eq!(g, vec![clk]);
    assert_eq!(e.len(), 9_999);
    let limit = if cfg!(debug_assertions) { 2000 } else { 100 };
    assert!(el.as_millis() < limit, "took {el:?}");
}

type Conn = (u8, u8); // (inst, net)
fn build(n_inst: u8, n_net: u8, conns: &[Conn], drivers: &[Conn]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("p");
    let t = b.scalar(1, false);
    let nets: Vec<NetId> = (0..n_net)
        .map(|i| b.add_net(&format!("n{i}"), t, 1, NetKind::Wire, Loc::NONE))
        .collect();
    let pn = b.add_net("pp", t, 1, NetKind::Port, Loc::NONE);
    let p = b.add_port("pp", PortDir::Input, t, pn, Loc::NONE);
    let insts: Vec<InstId> = (0..n_inst)
        .map(|i| b.add_instance(&format!("u{i}"), child(), &[], "", Loc::NONE))
        .collect();
    for &(i, n) in conns {
        b.connect(
            insts[(i % n_inst) as usize],
            p,
            &[NetSlice {
                net: nets[(n % n_net) as usize],
                msb: 0,
                lsb: 0,
            }],
        );
    }
    for &(i, n) in drivers {
        b.add_driver(
            nets[(n % n_net) as usize],
            DriverKind::InstanceOutput,
            (i % n_inst) as u32,
            0,
            0,
        );
    }
    b.build()
}

proptest! {
    #[test]
    fn edge_invariants(
        conns in prop::collection::vec((0u8..8, 0u8..10), 0..60),
        drivers in prop::collection::vec((0u8..8, 0u8..10), 0..10),
        k in 0usize..6,
        seed in 0u64..1000,
    ) {
        let db = build(8, 10, &conns, &drivers);
        let opts = GlobalOptions { k, name_regexes: vec![] };
        let globals: BTreeSet<NetId> = find_global_nets(&db, &opts).into_iter().collect();
        let edges = merge_parallel_edges_with(&db, &opts);
        // oracle: sum(distinct insts per non-global net - 1)
        let mut per: std::collections::BTreeMap<u8, BTreeSet<u8>> = Default::default();
        for &(i, n) in &conns { per.entry(n % 10).or_default().insert(i % 8); }
        let expect: usize = per.iter()
            .filter(|(n, _)| !globals.contains(&NetId(**n as u32)))
            .map(|(_, s)| s.len() - 1).sum();
        let sum: usize = edges.iter().map(|e| e.count as usize).sum();
        prop_assert_eq!(sum, expect);
        // ordering / normalisation
        prop_assert!(edges.windows(2).all(|w| (w[0].a, w[0].b) < (w[1].a, w[1].b)));
        prop_assert!(edges.iter().all(|e| e.a < e.b && !e.nets.is_empty()
            && e.nets.iter().all(|n| !globals.contains(n))));
        // determinism under connection order
        let mut shuf = conns.clone();
        let len = shuf.len();
        if len > 1 { shuf.rotate_left((seed as usize) % len); shuf.reverse(); }
        let db2 = build(8, 10, &shuf, &drivers);
        prop_assert_eq!(edges, merge_parallel_edges_with(&db2, &opts));
        // lossless: rails + edges cover all refs of global nets
        let r = rails(&db, &globals.iter().copied().collect::<Vec<_>>());
        prop_assert_eq!(r.len(), globals.len());
    }
}
