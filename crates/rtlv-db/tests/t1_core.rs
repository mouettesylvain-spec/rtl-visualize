use proptest::prelude::*;
use rtlv_db::*;

fn child_iface(width: u32) -> InterfaceHash {
    let mut b = ModuleDbBuilder::new("child");
    let t = b.scalar(width, false);
    let n = b.add_net("a", t, width, NetKind::Port, Loc::NONE);
    b.add_port("a", PortDir::Input, t, n, Loc::NONE);
    b.build().interface_hash()
}

/// Hand-built parent with a resolved child, struct type, params, slices and drivers.
fn fixture(source: &[u8], child_width: u32, extra_internal_net: bool) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("top");
    b.set_source("top.sv", 1, 40)
        .set_slang_version("test-1.0")
        .set_source_hash(hash_source(source));
    let l1 = b.scalar(1, false);
    let l8 = b.scalar(8, false);
    let (lo, hi) = (b.intern("lo"), b.intern("hi"));
    let st = b.add_type(TypeDef::PackedStruct {
        fields: vec![
            StructField {
                name: lo,
                ty: l8,
                msb: 7,
                lsb: 0,
            },
            StructField {
                name: hi,
                ty: l8,
                msb: 15,
                lsb: 8,
            },
        ],
    });
    let _arr = b.add_type(TypeDef::UnpackedArray { elem: l8, len: 4 });
    b.add_param("W", ParamKind::Param, l8, "8", true);
    b.add_param("D", ParamKind::LocalParam, l8, "2", false);
    let loc = b.loc("top.sv", 3, 5);
    let clk = b.add_net("clk", l1, 1, NetKind::Port, loc);
    let bus = b.add_net("bus", st, 16, NetKind::Port, loc);
    let w = b.add_net("w", l8, 8, NetKind::Wire, Loc::NONE);
    if extra_internal_net {
        b.add_net("extra", l8, 8, NetKind::Reg, Loc::NONE);
    }
    b.add_port("clk", PortDir::Input, l1, clk, loc);
    b.add_port("bus", PortDir::Output, st, bus, loc);
    let child = b.add_instance(
        "u_child",
        ChildRef::Resolved {
            key: ModuleKey([7; 32]),
            interface_hash: child_iface(child_width),
        },
        &[("W", "8")],
        "",
        loc,
    );
    let ext = b.intern("ext_ip");
    b.add_instance(
        "u_ext",
        ChildRef::Unresolved { def_name: ext },
        &[],
        "g[0]",
        Loc::NONE,
    );
    b.connect(
        child,
        PortId(0),
        &[
            NetSlice {
                net: w,
                msb: 3,
                lsb: 0,
            },
            NetSlice {
                net: clk,
                msb: 0,
                lsb: 0,
            },
        ],
    );
    b.add_driver(bus, DriverKind::Process, 0, 15, 8);
    b.add_driver(w, DriverKind::InstanceOutput, child.0, 7, 0);
    b.add_driver(bus, DriverKind::Assign, 1, 7, 0);
    b.build()
}

#[test]
fn golden_dump() {
    insta::assert_snapshot!(fixture(b"src", 8, false).debug_dump());
}

#[test]
fn drivers_sorted_and_queryable() {
    let db = fixture(b"src", 8, false);
    assert_eq!(db.drivers_of(NetId(1)).len(), 2);
    assert_eq!(db.drivers_of(NetId(0)).len(), 0);
    assert_eq!(db.drivers_of(NetId(2)).len(), 1);
    let c = db.connections[0];
    assert_eq!(db.slices(&c).len(), 2);
}

#[test]
fn key_stable_and_sensitive() {
    let a = fixture(b"src", 8, false);
    assert_eq!(a.key(), fixture(b"src", 8, false).key());
    assert_ne!(a.key(), fixture(b"src2", 8, false).key(), "source hash");
    assert_ne!(
        a.key(),
        fixture(b"src", 9, false).key(),
        "child interface hash"
    );
    // internals do not change the key (only def/params/source/child ifaces do)
    assert_eq!(a.key(), fixture(b"src", 8, true).key());
}

#[test]
fn key_param_sensitive_and_order_insensitive() {
    let sh = hash_source(b"x");
    let k1 = ModuleKey::compute("m", &[("A", "1"), ("B", "2")], &sh, &[]);
    let k2 = ModuleKey::compute("m", &[("B", "2"), ("A", "1")], &sh, &[]);
    let k3 = ModuleKey::compute("m", &[("A", "1"), ("B", "3")], &sh, &[]);
    let k4 = ModuleKey::compute("n", &[("A", "1"), ("B", "2")], &sh, &[]);
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);
    assert_ne!(k1, k4);
}

#[test]
fn interface_hash_ignores_internals_but_not_ports() {
    let a = fixture(b"src", 8, false);
    let b = fixture(b"src", 8, true); // extra internal net
    let c = fixture(b"other source", 8, false);
    assert_eq!(a.interface_hash(), b.interface_hash());
    assert_eq!(a.interface_hash(), c.interface_hash());
    assert_ne!(child_iface(8), child_iface(9));
}

#[test]
fn roundtrip_fixture() {
    let db = fixture(b"src", 8, true);
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(format!("{}.rtlvdb", db.key()));
    db.write_to(&p).unwrap();
    assert_eq!(ModuleDb::open(&p).unwrap(), db);
}

#[test]
fn empty_module() {
    let db = ModuleDbBuilder::new("empty").build();
    assert!(db.nets.is_empty() && db.ports.is_empty());
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("e.rtlvdb");
    db.write_to(&p).unwrap();
    assert_eq!(ModuleDb::open(&p).unwrap(), db);
    assert_eq!(db.def_name(), "empty");
}

#[test]
fn schema_version_mismatch() {
    let mut bytes = fixture(b"src", 8, false).to_bytes().unwrap();
    assert_eq!(schema_version(), SCHEMA_VERSION);
    bytes[8..12].copy_from_slice(&(SCHEMA_VERSION + 1).to_le_bytes());
    match ModuleDb::from_bytes(&bytes) {
        Err(DbError::SchemaMismatch { found, expected }) => {
            assert_eq!(found, SCHEMA_VERSION + 1);
            assert_eq!(expected, SCHEMA_VERSION);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn truncated_and_corrupt_files_error() {
    let bytes = fixture(b"src", 8, false).to_bytes().unwrap();
    // every truncation point must be a typed error, never a panic
    for n in (0..bytes.len()).step_by(7).chain([bytes.len() - 1]) {
        assert!(ModuleDb::from_bytes(&bytes[..n]).is_err(), "len {n}");
    }
    // bit flips anywhere
    for i in (0..bytes.len()).step_by(5) {
        let mut b = bytes.clone();
        b[i] ^= 0x5a;
        assert!(ModuleDb::from_bytes(&b).is_err(), "flip {i}");
    }
    assert!(matches!(
        ModuleDb::from_bytes(b"garbage garbage garbage"),
        Err(DbError::BadMagic)
    ));
    // via the file path too
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.rtlvdb");
    std::fs::write(&p, &bytes[..bytes.len() / 2]).unwrap();
    assert!(ModuleDb::open(&p).is_err());
    std::fs::write(&p, b"").unwrap();
    assert!(matches!(ModuleDb::open(&p), Err(DbError::Truncated)));
    assert!(matches!(
        ModuleDb::open(dir.path().join("missing")),
        Err(DbError::Io(_))
    ));
}

#[test]
fn big_module_roundtrip_fast() {
    let mut b = ModuleDbBuilder::new("big");
    let t = b.scalar(8, false);
    for i in 0..100_000u32 {
        let n = b.add_net(&format!("net_{i}"), t, 8, NetKind::Wire, Loc::NONE);
        if i % 10 == 0 {
            b.add_driver(n, DriverKind::Assign, i, 7, 0);
        }
    }
    let db = b.build();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("big.rtlvdb");
    let t0 = std::time::Instant::now();
    db.write_to(&p).unwrap();
    let got = ModuleDb::open(&p).unwrap();
    let el = t0.elapsed();
    assert_eq!(got.nets.len(), 100_000);
    assert!(el.as_secs_f64() < 1.0, "write+open took {el:?}");
}

// ---- proptest ----

#[derive(Debug, Clone)]
struct Spec {
    names: Vec<String>,
    widths: Vec<u32>,
    n_inst: usize,
    slices: Vec<(u8, u8, u8)>,
    params: Vec<(String, String)>,
}

fn spec() -> impl Strategy<Value = Spec> {
    (
        proptest::collection::vec("[a-z_]{0,6}", 0..12),
        proptest::collection::vec(1u32..64, 0..12),
        0usize..4,
        proptest::collection::vec((any::<u8>(), 0u8..63, 0u8..63), 0..8),
        proptest::collection::vec(("[A-Z]{1,3}", "[0-9]{1,3}"), 0..4),
    )
        .prop_map(|(names, widths, n_inst, slices, params)| Spec {
            names,
            widths,
            n_inst,
            slices,
            params,
        })
}

fn build(s: &Spec, src: &[u8]) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("p");
    b.set_source_hash(hash_source(src));
    let t = b.scalar(1, true);
    for (n, v) in &s.params {
        b.add_param(n, ParamKind::Param, t, v, false);
    }
    let mut nets = Vec::new();
    for (i, w) in s.widths.iter().enumerate() {
        let name = s.names.get(i).cloned().unwrap_or_default();
        let ty = b.scalar(*w, false);
        nets.push(b.add_net(&name, ty, *w, NetKind::Wire, Loc::NONE));
    }
    if !nets.is_empty() {
        let p = b.add_port("po", PortDir::Output, t, nets[0], Loc::NONE);
        for i in 0..s.n_inst {
            let inst = b.add_instance(
                &format!("i{i}"),
                ChildRef::Unresolved { def_name: StrId(0) },
                &[],
                "",
                Loc::NONE,
            );
            let sl: Vec<NetSlice> = s
                .slices
                .iter()
                .map(|(n, m, l)| NetSlice {
                    net: nets[*n as usize % nets.len()],
                    msb: *m as u32,
                    lsb: *l as u32,
                })
                .collect();
            b.connect(inst, p, &sl);
            b.add_driver(
                nets[i % nets.len()],
                DriverKind::InstanceOutput,
                inst.0,
                0,
                0,
            );
        }
    }
    b.build()
}

proptest! {
    #[test]
    fn roundtrip_equality(s in spec()) {
        let db = build(&s, b"s");
        let bytes = db.to_bytes().unwrap();
        prop_assert_eq!(&ModuleDb::from_bytes(&bytes).unwrap(), &db);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.rtlvdb");
        db.write_to(&p).unwrap();
        prop_assert_eq!(ModuleDb::open(&p).unwrap(), db);
    }

    #[test]
    fn key_stability_and_sensitivity(s in spec()) {
        let a = build(&s, b"s");
        prop_assert_eq!(a.key(), build(&s, b"s").key());
        prop_assert_eq!(a.interface_hash(), build(&s, b"s").interface_hash());
        let c = build(&s, b"t");
        prop_assert_ne!(a.key(), c.key());
        prop_assert_eq!(a.interface_hash(), c.interface_hash());
    }

    #[test]
    fn corrupt_never_panics(s in spec(), idx in any::<usize>(), x in 1u8..=255) {
        let mut bytes = build(&s, b"s").to_bytes().unwrap();
        let i = idx % bytes.len();
        bytes[i] ^= x;
        prop_assert!(ModuleDb::from_bytes(&bytes).is_err());
    }
}
