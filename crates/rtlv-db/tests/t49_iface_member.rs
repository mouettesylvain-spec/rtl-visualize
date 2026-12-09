//! T49a: interface member nets (schema v8, ADR-0014): builder, round trip, schema mismatch,
//! trace/references crossing into the interface instance, connectivity silence.

use rtlv_db::*;

fn sl(net: NetId, msb: u32, lsb: u32) -> NetSlice {
    NetSlice { net, msb, lsb }
}

fn resolved(db: &ModuleDb) -> ChildRef {
    ChildRef::Resolved {
        key: db.key(),
        interface_hash: db.interface_hash(),
    }
}

fn span(b: &mut ModuleDbBuilder, line: u32) -> SrcSpan {
    b.span("f.sv", line, 1, line, 5)
}

/// `chk(input [3:0] i)`: reads its input.
fn checker() -> ModuleDb {
    let mut b = ModuleDbBuilder::new("chk");
    b.set_source_hash(hash_source(b"chk"));
    let t = b.scalar(4, false);
    let i = b.add_net("i", t, 4, NetKind::Port, Loc::NONE);
    b.add_port("i", PortDir::Input, t, i, Loc::NONE);
    b.set_references_complete();
    b.build()
}

/// `interface bus_if(input clk); logic [3:0] debug_req, y; struct packed {..} s;
///  assign y = debug_req; chk u_chk(.i(debug_req)); endinterface`
fn bus_if(chk: &ModuleDb) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("bus_if");
    b.set_source_hash(hash_source(b"bus_if"));
    let t1 = b.scalar(1, false);
    let t4 = b.scalar(4, false);
    let clk = b.add_net("clk", t1, 1, NetKind::Port, Loc::NONE);
    b.add_port("clk", PortDir::Input, t1, clk, Loc::NONE);
    let req = b.add_net("debug_req", t4, 4, NetKind::Wire, Loc::NONE);
    let y = b.add_net("y", t4, 4, NetKind::Wire, Loc::NONE);
    let s = b.add_net("s", t4, 4, NetKind::Wire, Loc::NONE);
    let z = b.add_net("z", t4, 4, NetKind::Wire, Loc::NONE);
    let u = b.add_instance("u_chk", resolved(chk), &[], "u_chk", Loc::NONE);
    b.connect(u, PortId(0), &[sl(req, 3, 0)]);
    b.add_driver(y, DriverKind::Assign, 0, 3, 0);
    b.add_flow(&[sl(req, 3, 0)], &[sl(y, 3, 0)], FlowKind::Assign, 0);
    b.add_driver(z, DriverKind::Assign, 1, 3, 0);
    b.add_flow(&[sl(s, 3, 0)], &[sl(z, 3, 0)], FlowKind::Assign, 1);
    let sp = span(&mut b, 10);
    b.add_reference(req, 3, 0, RefRole::Read, RefOwner::Assign(0), sp);
    let sp = span(&mut b, 10);
    b.add_reference(y, 3, 0, RefRole::Write, RefOwner::Assign(0), sp);
    let o = b.pin_owner(u, "i");
    let sp = span(&mut b, 11);
    b.add_reference(req, 3, 0, RefRole::PinIn, o, sp);
    let _ = s;
    b.set_references_complete();
    b.build()
}

/// `dut(input [3:0] debug_req_i, output [3:0] q_o)`: `assign q_o = debug_req_i`.
fn dut() -> ModuleDb {
    let mut b = ModuleDbBuilder::new("dut");
    b.set_source_hash(hash_source(b"dut"));
    let t4 = b.scalar(4, false);
    let i = b.add_net("debug_req_i", t4, 4, NetKind::Port, Loc::NONE);
    b.add_port("debug_req_i", PortDir::Input, t4, i, Loc::NONE);
    let q = b.add_net("q_o", t4, 4, NetKind::Port, Loc::NONE);
    b.add_port("q_o", PortDir::Output, t4, q, Loc::NONE);
    b.add_driver(q, DriverKind::Assign, 0, 3, 0);
    b.add_flow(&[sl(i, 3, 0)], &[sl(q, 3, 0)], FlowKind::Assign, 0);
    b.set_references_complete();
    b.build()
}

struct Top {
    db: ModuleDb,
    member: NetId,
    q_member: NetId,
    nested: NetId,
    missing: NetId,
}

/// `module tb; bus_if dut_if(clk); dut dut(.debug_req_i(dut_if.debug_req), .q_o(dut_if.z));
///  assign x = dut_if.s.f; assign w = dut_if.nope; endmodule`
fn top(iface: &ModuleDb, d: &ModuleDb, iface_child: Option<ChildRef>) -> Top {
    let mut b = ModuleDbBuilder::new("tb");
    b.set_source_hash(hash_source(b"tb"));
    let t1 = b.scalar(1, false);
    let t4 = b.scalar(4, false);
    let clk = b.add_net("clk", t1, 1, NetKind::Wire, Loc::NONE);
    let x = b.add_net("x", t4, 4, NetKind::Wire, Loc::NONE);
    let w = b.add_net("w", t4, 4, NetKind::Wire, Loc::NONE);
    let child = iface_child.unwrap_or_else(|| resolved(iface));
    let ii = b.add_instance("dut_if", child, &[], "dut_if", Loc::NONE);
    let di = b.add_instance("dut", resolved(d), &[], "dut", Loc::NONE);
    if matches!(child, ChildRef::Resolved { .. }) {
        b.connect(ii, PortId(0), &[sl(clk, 0, 0)]);
    }
    let l1 = b.loc("f.sv", 3, 20);
    let member = b.add_iface_member_net(ii, "debug_req", t4, l1);
    let q_member = b.add_iface_member_net(ii, "z", t4, Loc::NONE);
    let nested = b.add_iface_member_net(ii, "s.f", t1, Loc::NONE);
    let missing = b.add_iface_member_net(ii, "nope", t4, Loc::NONE);
    b.connect(di, PortId(0), &[sl(member, 3, 0)]);
    b.connect(di, PortId(1), &[sl(q_member, 3, 0)]);
    let o = b.pin_owner(di, "debug_req_i");
    let sp = span(&mut b, 3);
    b.add_reference(member, 3, 0, RefRole::PinIn, o, sp);
    let o = b.pin_owner(di, "q_o");
    let sp = span(&mut b, 4);
    b.add_reference(q_member, 3, 0, RefRole::PinOut, o, sp);
    b.add_driver(x, DriverKind::Assign, 0, 0, 0);
    b.add_flow(&[sl(nested, 0, 0)], &[sl(x, 0, 0)], FlowKind::Assign, 0);
    b.add_driver(w, DriverKind::Assign, 1, 3, 0);
    b.add_flow(&[sl(missing, 3, 0)], &[sl(w, 3, 0)], FlowKind::Assign, 1);
    let sp = span(&mut b, 5);
    b.add_reference(nested, 0, 0, RefRole::Read, RefOwner::Assign(0), sp);
    let sp = span(&mut b, 6);
    b.add_reference(missing, 3, 0, RefRole::Read, RefOwner::Assign(1), sp);
    // dedup: same (inst, member) gives the same net, first type/loc kept
    assert_eq!(
        b.add_iface_member_net(ii, "debug_req", t1, Loc::NONE),
        member
    );
    b.set_references_complete();
    Top {
        db: b.build(),
        member,
        q_member,
        nested,
        missing,
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    d: Design,
    t: Top,
}

fn fixture(unresolved_iface: bool) -> Fx {
    let c = checker();
    let i = bus_if(&c);
    let du = dut();
    let ghost = unresolved_iface.then_some(ChildRef::Unresolved { def_name: StrId(0) });
    let t = top(&i, &du, ghost);
    let dir = tempfile::tempdir().unwrap();
    for m in [&c, &i, &du, &t.db] {
        m.write_to(module_file(dir.path(), &m.key())).unwrap();
    }
    let index = dir.path().join("index.json");
    DesignIndex::new("t", &[("tb", t.db.key())])
        .write_to(&index)
        .unwrap();
    let d = Design::open(&index).unwrap();
    Fx { _dir: dir, d, t }
}

fn net_named(db: &ModuleDb, name: &str) -> NetId {
    NetId(
        db.nets
            .iter()
            .position(|n| db.string(n.name) == name)
            .unwrap() as u32,
    )
}

/// `(path, net name, bits)` of every visited net.
type Visit = (String, String, Vec<(u32, u32)>);

fn visited(d: &Design, nets: &[TraceNet]) -> Vec<Visit> {
    let mut v: Vec<_> = nets
        .iter()
        .map(|n| {
            let db = d.module(&n.module).unwrap();
            (
                d.path_string(&n.hier).unwrap(),
                db.string(db.nets[n.net.idx()].name).to_owned(),
                n.bits.clone(),
            )
        })
        .collect();
    v.sort();
    v
}

fn has(v: &[Visit], path: &str, net: &str) -> bool {
    v.iter().any(|(p, n, _)| p == path && n == net)
}

#[test]
fn member_net_builder_round_trip_and_dump() {
    let c = checker();
    let i = bus_if(&c);
    let t = top(&i, &dut(), None);
    let db = &t.db;
    let n = &db.nets[t.member.idx()];
    assert_eq!(db.string(n.name), "dut_if.debug_req");
    assert_eq!(n.width, 4);
    assert_eq!(n.loc.line, 3);
    match n.kind {
        NetKind::IfaceMember { inst, member } => {
            assert_eq!(inst, InstId(0));
            assert_eq!(db.string(member), "debug_req");
        }
        k => panic!("wrong kind {k:?}"),
    }
    assert_eq!(db.string(db.nets[t.nested.idx()].name), "dut_if.s.f");
    assert_eq!(db.nets[t.nested.idx()].width, 1);
    assert_eq!(db.nets.len(), 7, "dedup must not add a net");
    let back = ModuleDb::from_bytes(&db.to_bytes().unwrap()).unwrap();
    assert_eq!(&back, db);
    let dump = db.debug_dump();
    assert!(dump.starts_with("module tb (schema v8)"), "{dump}");
    assert!(
        dump.contains("net 3 dut_if.debug_req IfaceMember(inst=0 member=debug_req) ty=1 w=4"),
        "{dump}"
    );

    // Name from gen_path (element instance of an array in a generate block); width from type.
    let mut b = ModuleDbBuilder::new("m");
    let def_name = b.intern("x_if");
    let ii = b.add_instance(
        "x_if",
        ChildRef::Unresolved { def_name },
        &[],
        "g[1].x_if[0]",
        Loc::NONE,
    );
    let f = b.scalar(3, false);
    let s = b.add_type(TypeDef::PackedStruct {
        fields: vec![StructField {
            name: StrId(0),
            ty: f,
            msb: 9,
            lsb: 7,
        }],
    });
    let n1 = b.add_iface_member_net(ii, "rdata", s, Loc::NONE);
    let n2 = b.add_iface_member_net_width(ii, "wdata", f, 5, Loc::NONE);
    assert_eq!(b.type_width(s), 10);
    let m = b.build();
    assert_eq!(m.string(m.nets[n1.idx()].name), "g[1].x_if[0].rdata");
    assert_eq!(m.nets[n1.idx()].width, 10);
    assert_eq!(m.nets[n2.idx()].width, 5);
}

#[test]
fn schema_v7_is_rejected() {
    assert_eq!(SCHEMA_VERSION, 8);
    let mut bytes = checker().to_bytes().unwrap();
    bytes[8..12].copy_from_slice(&7u32.to_le_bytes());
    assert!(matches!(
        ModuleDb::from_bytes(&bytes),
        Err(DbError::SchemaMismatch {
            found: 7,
            expected: 8
        })
    ));
}

#[test]
fn trace_dut_pin_through_member_into_interface() {
    let fx = fixture(false);
    let dpath = fx.d.resolve("tb.dut").unwrap().hier;
    let ddb = fx.d.module(&dpath_key(&fx.d, &dpath)).unwrap();
    let port_net = net_named(&ddb, "debug_req_i");
    let t = fx.d.trace(&dpath, port_net, Some((1, 2))).unwrap();
    let v = visited(&fx.d, &t.nets);
    assert!(
        v.contains(&("tb".into(), "dut_if.debug_req".into(), vec![(1, 2)])),
        "{v:?}"
    );
    assert!(
        v.contains(&("tb.dut_if".into(), "debug_req".into(), vec![(1, 2)])),
        "{v:?}"
    );
    // reader inside the interface: assign y = debug_req, and the checker's input pin
    assert!(
        v.contains(&("tb.dut_if".into(), "y".into(), vec![(1, 2)])),
        "{v:?}"
    );
    assert!(has(&v, "tb.dut_if.u_chk", "i"), "{v:?}");
    let chk_load = t.loads.iter().any(|e| {
        fx.d.path_string(&e.hier).unwrap() == "tb.dut_if"
            && matches!(e.kind, EndpointKind::InstancePin { .. })
            && (e.lsb, e.msb) == (1, 2)
    });
    assert!(chk_load, "{:?}", t.loads);
    assert!(t.drivers.iter().any(|e| {
        fx.d.path_string(&e.hier).unwrap() == "tb.dut_if"
            && e.kind
                == EndpointKind::Driver {
                    kind: DriverKind::Assign,
                    target: 0,
                }
    }));

    // Backwards: from inside the interface up to the DUT pin.
    let ipath = fx.d.resolve("tb.dut_if").unwrap().hier;
    let idb = fx.d.module(&dpath_key(&fx.d, &ipath)).unwrap();
    let t =
        fx.d.trace(&ipath, net_named(&idb, "debug_req"), None)
            .unwrap();
    let v = visited(&fx.d, &t.nets);
    assert!(has(&v, "tb", "dut_if.debug_req"), "{v:?}");
    assert!(
        v.contains(&("tb.dut".into(), "debug_req_i".into(), vec![(0, 3)])),
        "{v:?}"
    );
    assert!(has(&v, "tb.dut", "q_o"), "{v:?}");

    // DUT output driving a member: q_o -> dut_if.z -> z inside the interface.
    let t = fx.d.trace(&dpath, net_named(&ddb, "q_o"), None).unwrap();
    let v = visited(&fx.d, &t.nets);
    assert!(
        has(&v, "tb", "dut_if.z") && has(&v, "tb.dut_if", "z"),
        "{v:?}"
    );
}

fn dpath_key(d: &Design, h: &HierPath) -> ModuleKey {
    d.module_chain(h)
        .unwrap()
        .last()
        .copied()
        .flatten()
        .unwrap()
}

#[test]
fn nested_and_missing_members() {
    let fx = fixture(false);
    let top = fx.d.resolve("tb").unwrap().hier;
    // `s.f` is not a net of the interface: crosses at the whole `s`.
    let t = fx.d.trace(&top, fx.t.nested, None).unwrap();
    let v = visited(&fx.d, &t.nets);
    assert!(
        v.contains(&("tb.dut_if".into(), "s".into(), vec![(0, 3)])),
        "{v:?}"
    );
    assert!(has(&v, "tb.dut_if", "z"), "{v:?}");
    // `nope` does not exist: stop, no panic.
    let t = fx.d.trace(&top, fx.t.missing, None).unwrap();
    let v = visited(&fx.d, &t.nets);
    assert!(v.iter().all(|(p, _, _)| p == "tb"), "{v:?}");
    assert!(has(&v, "tb", "w"));
    // Unresolved interface instance: stop, no panic.
    let fx = fixture(true);
    let t = fx.d.trace(&top_of(&fx), fx.t.member, None).unwrap();
    let v = visited(&fx.d, &t.nets);
    assert!(has(&v, "tb.dut", "debug_req_i"), "{v:?}");
    assert!(v.iter().all(|(p, _, _)| p != "tb.dut_if"), "{v:?}");
}

fn top_of(fx: &Fx) -> HierPath {
    fx.d.resolve("tb").unwrap().hier
}

#[test]
fn references_follow_member_into_interface() {
    let fx = fixture(false);
    let r = fx.d.references(&top_of(&fx), fx.t.member, None).unwrap();
    let paths: Vec<String> = r
        .groups
        .iter()
        .map(|g| fx.d.path_string(&g.hier).unwrap())
        .collect();
    assert!(paths.contains(&"tb.dut_if".to_owned()), "{paths:?}");
    assert!(paths.contains(&"tb.dut".to_owned()), "{paths:?}");
    let g = r
        .groups
        .iter()
        .find(|g| fx.d.path_string(&g.hier).unwrap() == "tb.dut_if")
        .unwrap();
    let roles: Vec<RefRole> = g.refs.iter().map(|r| r.role).collect();
    assert_eq!(roles, vec![RefRole::Read, RefRole::PinIn]);
    // Not through logic: `y` is not part of the signal.
    assert_eq!(g.nets.len(), 1);
}

#[test]
fn connectivity_never_flags_member_nets() {
    let fx = fixture(false);
    let Connectivity::Known(rep) = fx.d.connectivity(&fx.t.db.key()).unwrap() else {
        panic!("expected known");
    };
    for n in [fx.t.member, fx.t.q_member, fx.t.nested, fx.t.missing] {
        assert!(
            rep.nets.iter().all(|i| i.net != n),
            "member net {n:?} flagged: {rep:?}"
        );
    }
    // A member net with no uses at all is not Unused either.
    let mut b = ModuleDbBuilder::new("m");
    b.set_source_hash(hash_source(b"m"));
    let t = b.scalar(4, false);
    let def_name = b.intern("x_if");
    let ii = b.add_instance(
        "x_if",
        ChildRef::Unresolved { def_name },
        &[],
        "",
        Loc::NONE,
    );
    b.add_iface_member_net(ii, "a", t, Loc::NONE);
    let plain = b.add_net("plain", t, 4, NetKind::Wire, Loc::NONE);
    b.set_references_complete();
    let m = b.build();
    let dir = tempfile::tempdir().unwrap();
    m.write_to(module_file(dir.path(), &m.key())).unwrap();
    let index = dir.path().join("index.json");
    DesignIndex::new("t", &[("m", m.key())])
        .write_to(&index)
        .unwrap();
    let d = Design::open(&index).unwrap();
    let Connectivity::Known(rep) = d.connectivity(&m.key()).unwrap() else {
        panic!("expected known");
    };
    assert_eq!(rep.nets.len(), 1, "{rep:?}");
    assert_eq!(rep.nets[0].net, plain);
    assert_eq!(m.string(m.nets[0].name), "x_if.a");
}
