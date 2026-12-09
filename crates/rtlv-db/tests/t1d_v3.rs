use proptest::prelude::*;
use rtlv_db::*;

fn sl(net: u32, msb: u32, lsb: u32) -> NetSlice {
    NetSlice {
        net: NetId(net),
        msb,
        lsb,
    }
}

fn resolved(db: &ModuleDb) -> ChildRef {
    ChildRef::Resolved {
        key: db.key(),
        interface_hash: db.interface_hash(),
    }
}

/// feed-through module: `a` in, `y` out on one net.
fn leaf(name: &str, children: &[(&str, &ModuleDb)]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new(name);
    b.set_source_hash(hash_source(name.as_bytes()));
    let t = b.scalar(4, false);
    let a = b.add_net("a", t, 4, NetKind::Port, Loc::NONE);
    b.add_port("a", PortDir::Input, t, a, Loc::NONE);
    b.add_port("y", PortDir::Output, t, a, Loc::NONE);
    for (n, c) in children {
        b.add_instance(n, resolved(c), &[], "", Loc::NONE);
    }
    b.build()
}

struct Fx {
    _dir: tempfile::TempDir,
    d: Design,
}

fn open(dbs: &[&ModuleDb], root: &ModuleDb) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    for d in dbs.iter().chain(std::iter::once(&root)) {
        d.write_to(module_file(dir.path(), &d.key())).unwrap();
    }
    let index = dir.path().join("index.json");
    DesignIndex::new("t", &[("top", root.key())])
        .write_to(&index)
        .unwrap();
    Fx {
        d: Design::open(&index).unwrap(),
        _dir: dir,
    }
}

#[test]
fn resolve_gen_path_label() {
    let l = leaf("leaf", &[]);
    // `inner` has an instance `u` of leaf, and is itself instantiated as g[1].u in mid.
    let inner = leaf("inner", &[("u", &l)]);
    let mut b = ModuleDbBuilder::new("mid");
    b.set_source_hash(hash_source(b"mid"));
    b.add_instance("u", resolved(&inner), &[], "g[1].u", Loc::NONE);
    b.add_instance("plain", resolved(&l), &[], "", Loc::NONE);
    b.add_instance("u", resolved(&l), &[], "g[0].u", Loc::NONE);
    let mid = b.build();
    let mut b = ModuleDbBuilder::new("top");
    b.set_source_hash(hash_source(b"top"));
    b.add_instance("u_mid", resolved(&mid), &[], "", Loc::NONE);
    let top = b.build();
    let fx = open(&[&l, &inner, &mid], &top);
    let d = &fx.d;

    let r = d.resolve("top.u_mid.g[1].u").unwrap();
    assert_eq!(r.hier.insts, vec![InstId(0), InstId(0)]);
    assert_eq!(r.target, Target::Module(inner.key()));
    // child named like the generate instance: g[1].u.u is the child `u` of inner
    let r = d.resolve("top.u_mid.g[1].u.u").unwrap();
    assert_eq!(r.hier.insts, vec![InstId(0), InstId(0), InstId(0)]);
    assert_eq!(r.target, Target::Module(l.key()));
    // legacy gen_path.name form still works
    let r = d.resolve("top.u_mid.g[0].u.u").unwrap();
    assert_eq!(r.hier.insts, vec![InstId(0), InstId(2)]);
    assert_eq!(r.target, Target::Module(l.key()));
    let r = d.resolve("top.u_mid.g[0].u").unwrap();
    assert_eq!(r.hier.insts, vec![InstId(0), InstId(2)]);
    // plain names unchanged
    assert_eq!(
        d.resolve("top.u_mid.plain").unwrap().hier.insts[1],
        InstId(1)
    );
    assert!(matches!(
        d.resolve("top.u_mid.g[2].u"),
        Err(DesignError::PathNotFound { .. })
    ));
    assert!(d.resolve("top.u_mid.nope").is_err());
}

fn flagged() -> ModuleDb {
    let mut b = ModuleDbBuilder::new("top");
    b.set_source_hash(hash_source(b"top"));
    let t = b.scalar(4, false);
    let x = b.add_net("x", t, 4, NetKind::Port, Loc::NONE);
    let y = b.add_net("y", t, 4, NetKind::Wire, Loc::NONE);
    b.add_port("x", PortDir::Input, t, x, Loc::NONE);
    let ghost = b.intern("Ghost");
    let g = b.add_instance(
        "g",
        ChildRef::Unresolved { def_name: ghost },
        &[],
        "",
        Loc::NONE,
    );
    let loc = b.loc("f.sv", 3, 4);
    b.connect_unresolved(g, "din", Some(PortDir::Input), &[sl(0, 3, 0)]);
    b.connect_unresolved(g, "dout", None, &[sl(1, 3, 2), sl(0, 1, 0)]);
    b.add_connection_flag(g, "din", ConnFlagKind::ComplexExpr, "a + b", loc);
    b.add_connection_flag(g, "bus", ConnFlagKind::DynamicIndex, "v[i]", Loc::NONE);
    let _ = y;
    b.build()
}

#[test]
fn unresolved_connection_roundtrip_and_trace() {
    let m = flagged();
    assert_eq!(m.meta.schema_version, 8);
    let back = ModuleDb::from_bytes(&m.to_bytes().unwrap()).unwrap();
    assert_eq!(back, m);
    assert_eq!(back.unresolved_conns.len(), 2);
    assert_eq!(back.flags_of(InstId(0)).count(), 2);
    insta::assert_snapshot!(m.debug_dump());

    let fx = open(&[], &m);
    let top = fx.d.resolve("top").unwrap().hier;
    let t = fx.d.trace(&top, NetId(0), None).unwrap();
    let mut u: Vec<_> = t
        .unresolved
        .iter()
        .map(|e| match &e.kind {
            EndpointKind::Unresolved { inst, port_name } => {
                (inst.0, port_name.clone(), e.lsb, e.msb)
            }
            k => panic!("{k:?}"),
        })
        .collect();
    u.sort();
    // dout: slices MSB-first => n0[1:0] is dout[1:0], n1[3:2] is dout[3:2]
    assert_eq!(u, vec![(0, "din".into(), 0, 3), (0, "dout".into(), 0, 1)]);
    let t = fx.d.trace(&top, NetId(1), None).unwrap();
    assert_eq!(t.unresolved.len(), 1);
    assert_eq!((t.unresolved[0].lsb, t.unresolved[0].msb), (2, 3));
}

#[test]
fn old_schema_files_rejected() {
    let mut bytes = flagged().to_bytes().unwrap();
    bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
    assert!(matches!(
        ModuleDb::from_bytes(&bytes),
        Err(DbError::SchemaMismatch {
            found: 2,
            expected: 8
        })
    ));
}

proptest! {
    #[test]
    fn flags_roundtrip(
        items in proptest::collection::vec(("[a-z]{0,5}", 0u8..3, "[ -~]{0,12}", any::<bool>(), 0u32..50), 0..10)
    ) {
        let mut b = ModuleDbBuilder::new("m");
        let t = b.scalar(8, false);
        let n = b.add_net("n", t, 8, NetKind::Wire, Loc::NONE);
        let inst = b.add_instance("i", ChildRef::Unresolved { def_name: StrId(0) }, &[], "", Loc::NONE);
        for (p, k, txt, unres, line) in &items {
            let kind = [ConnFlagKind::ComplexExpr, ConnFlagKind::DynamicIndex, ConnFlagKind::InterfaceConnection][*k as usize];
            let loc = b.loc("f.sv", *line, 1);
            b.add_connection_flag(inst, p, kind, txt, loc);
            if *unres {
                b.connect_unresolved(inst, p, None, &[NetSlice { net: n, msb: 7, lsb: 0 }]);
            }
        }
        let m = b.build();
        let back = ModuleDb::from_bytes(&m.to_bytes().unwrap()).unwrap();
        prop_assert_eq!(&back, &m);
        prop_assert_eq!(back.connection_flags.len(), items.len());
        for (f, (p, k, txt, _, line)) in back.connection_flags.iter().zip(&items) {
            prop_assert_eq!(back.string(f.child_port), p.as_str());
            prop_assert_eq!(back.string(f.text), txt.as_str());
            prop_assert_eq!(f.kind as u8, *k);
            prop_assert_eq!(f.loc.line, *line);
        }
    }
}
