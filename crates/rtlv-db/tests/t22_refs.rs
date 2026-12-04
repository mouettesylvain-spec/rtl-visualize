//! T22: reference records, hierarchy-following queries, connectivity, driver attribution.

use proptest::prelude::*;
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

struct Fx {
    _dir: tempfile::TempDir,
    d: Design,
    top: HierPath,
}

fn open(children: &[&ModuleDb], root: &ModuleDb) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    for d in children.iter().chain(std::iter::once(&root)) {
        d.write_to(module_file(dir.path(), &d.key())).unwrap();
    }
    let index = dir.path().join("index.json");
    DesignIndex::new("t", &[("top", root.key())])
        .write_to(&index)
        .unwrap();
    let d = Design::open(&index).unwrap();
    let top = d.resolve("top").unwrap().hier;
    Fx { _dir: dir, d, top }
}

/// Small helper around the builder: 4-bit nets, one line number per reference.
struct M {
    b: ModuleDbBuilder,
    t: TypeId,
    line: u32,
}

impl M {
    fn new(name: &str) -> M {
        let mut b = ModuleDbBuilder::new(name);
        b.set_source_hash(hash_source(name.as_bytes()));
        let t = b.scalar(4, false);
        M { b, t, line: 0 }
    }
    fn net(&mut self, name: &str) -> NetId {
        self.b.add_net(name, self.t, 4, NetKind::Wire, Loc::NONE)
    }
    fn port(&mut self, name: &str, dir: PortDir) -> (PortId, NetId) {
        let n = self.net(name);
        (self.b.add_port(name, dir, self.t, n, Loc::NONE), n)
    }
    fn inst(&mut self, name: &str, child: &ModuleDb) -> InstId {
        self.b
            .add_instance(name, resolved(child), &[], "", Loc::NONE)
    }
    fn ghost(&mut self, name: &str) -> InstId {
        let def_name = self.b.intern("Ghost");
        self.b
            .add_instance(name, ChildRef::Unresolved { def_name }, &[], "", Loc::NONE)
    }
    fn r(&mut self, n: NetId, msb: u32, lsb: u32, role: RefRole, owner: RefOwner) {
        self.line += 1;
        let s = self.b.span("f.sv", self.line, 1, self.line, 5);
        self.b.add_reference(n, msb, lsb, role, owner, s);
    }
    fn full(&mut self, n: NetId, role: RefRole) {
        self.r(n, 3, 0, role, RefOwner::Other);
    }
    fn pin(&mut self, n: NetId, role: RefRole, inst: InstId, port: &str) {
        let o = self.b.pin_owner(inst, port);
        self.r(n, 3, 0, role, o);
    }
    fn build(mut self) -> ModuleDb {
        self.b.set_references_complete();
        self.b.build()
    }
}

/// input `i`, output `o`, `assign o = i;`.
fn leaf() -> ModuleDb {
    let mut m = M::new("leaf");
    let (_, i) = m.port("i", PortDir::Input);
    let (_, o) = m.port("o", PortDir::Output);
    m.full(i, RefRole::Decl);
    m.full(o, RefRole::Decl);
    m.r(o, 3, 0, RefRole::Write, RefOwner::Assign(0));
    m.r(i, 3, 0, RefRole::Read, RefOwner::Assign(0));
    m.b.add_driver(o, DriverKind::Assign, 0, 3, 0);
    m.b.add_flow(&[sl(i, 3, 0)], &[sl(o, 3, 0)], FlowKind::Assign, 0);
    m.build()
}

fn known(fx: &Fx, db: &ModuleDb) -> ConnectivityReport {
    match fx.d.connectivity(&db.key()).unwrap() {
        Connectivity::Known(r) => r,
        Connectivity::Unknown => panic!("unknown"),
    }
}

fn issues(r: &ConnectivityReport) -> Vec<(u32, u32, u32, NetIssueKind)> {
    r.nets
        .iter()
        .map(|i| (i.net.0, i.msb, i.lsb, i.kind))
        .collect()
}

fn pins(r: &ConnectivityReport) -> Vec<(u32, u32, PortDir, u32, u32)> {
    r.open_pins
        .iter()
        .map(|p| (p.inst.0, p.port.0, p.dir, p.msb, p.lsb))
        .collect()
}

fn alone(db: &ModuleDb) -> ConnectivityReport {
    known(&open(&[], db), db)
}

// ---------- connectivity: nets ----------

#[test]
fn undriven_unread_unused() {
    use NetIssueKind::*;
    let mut m = M::new("top");
    let ok = m.net("ok");
    let undriven = m.net("undriven");
    let unread = m.net("unread");
    let unused = m.net("unused");
    for n in [ok, undriven, unread, unused] {
        m.full(n, RefRole::Decl);
    }
    m.full(ok, RefRole::Write);
    m.full(ok, RefRole::Read);
    m.full(undriven, RefRole::Read);
    m.full(unread, RefRole::Write);
    let r = alone(&m.build());
    assert_eq!(
        issues(&r),
        vec![(1, 3, 0, Undriven), (2, 3, 0, Unread), (3, 3, 0, Unused)]
    );
}

#[test]
fn every_role_counts() {
    use NetIssueKind::*;
    // (role, expected issue of a net that has only that use)
    for (role, want) in [
        (RefRole::Decl, Some(Unused)),
        (RefRole::Write, Some(Unread)),
        (RefRole::PinOut, Some(Unread)),
        (RefRole::Read, Some(Undriven)),
        (RefRole::Control, Some(Undriven)),
        (RefRole::Sensitivity, Some(Undriven)),
        (RefRole::PinIn, Some(Undriven)),
        (RefRole::PinInout, None),
        (RefRole::Opaque, None),
    ] {
        for owner in [RefOwner::Initial, RefOwner::Other, RefOwner::Decl] {
            let mut m = M::new("top");
            let n = m.net("n");
            m.r(n, 3, 0, role, owner);
            let got = issues(&alone(&m.build()));
            let want: Vec<_> = want.into_iter().map(|k| (0, 3, 0, k)).collect();
            assert_eq!(got, want, "{role:?} {owner:?}");
        }
    }
}

#[test]
fn issues_are_per_bit_range() {
    use NetIssueKind::*;
    let mut m = M::new("top");
    let n = m.net("n");
    m.r(n, 1, 0, RefRole::Write, RefOwner::Initial);
    m.r(n, 2, 1, RefRole::Read, RefOwner::Other);
    // Opaque hides exactly its own bits; an out-of-range reference is clamped.
    let o = m.net("o");
    m.r(o, 2, 2, RefRole::Opaque, RefOwner::Other);
    m.r(o, 99, 3, RefRole::Write, RefOwner::Other);
    m.r(o, 99, 40, RefRole::Read, RefOwner::Other);
    let r = alone(&m.build());
    assert_eq!(
        issues(&r),
        vec![
            (0, 0, 0, Unread),
            (0, 2, 2, Undriven),
            (0, 3, 3, Unused),
            (1, 1, 0, Unused),
            (1, 3, 3, Unread),
        ]
    );
}

#[test]
fn drivers_flows_and_ports_count() {
    use NetIssueKind::*;
    let mut m = M::new("top");
    let (_, i) = m.port("i", PortDir::Input); // 0: driven outside, read by flow
    let (_, o) = m.port("o", PortDir::Output); // 1: read outside, driven by flow
    let (_, iu) = m.port("iu", PortDir::Input); // 2: unread input
    let (_, ou) = m.port("ou", PortDir::Output); // 3: undriven output
    let (_, io) = m.port("io", PortDir::InOut); // 4: never reported
    let (_, rf) = m.port("rf", PortDir::Ref); // 5: never reported
    let d = m.net("d"); // 6: assign driver only
    let p = m.net("p"); // 7: `Port` driver entries do not count
    let pd = m.b.add_net("P", m.t, 4, NetKind::ParamDerived, Loc::NONE);
    let _ = (iu, ou, io, rf, pd);
    m.b.add_flow(&[sl(i, 3, 0)], &[sl(o, 3, 0)], FlowKind::Assign, 0);
    m.b.add_driver(d, DriverKind::Process, 1, 3, 0);
    m.b.add_driver(p, DriverKind::Port, 0, 3, 0);
    let r = alone(&m.build());
    assert_eq!(
        issues(&r),
        vec![
            (2, 3, 0, Unread),
            (3, 3, 0, Undriven),
            (6, 3, 0, Unread),
            (7, 3, 0, Unused),
        ]
    );
}

#[test]
fn interface_nets_are_never_reported() {
    let mut m = M::new("top");
    let ity = m.b.intern("bus_if");
    let ity = m.b.add_type(TypeDef::Interface {
        def: ity,
        modport: None,
    });
    let arr = m.b.add_type(TypeDef::UnpackedArray { elem: ity, len: 2 });
    let bus = m.b.add_net("bus", ity, 1, NetKind::Port, Loc::NONE);
    m.b.add_port("bus", PortDir::InOut, ity, bus, Loc::NONE);
    m.b.add_net("many", arr, 2, NetKind::Wire, Loc::NONE);
    m.net("bus.valid");
    m.net("many[1].valid");
    let g = m.ghost("if0");
    let _ = g;
    m.net("if0.ready");
    // dotted names that are not interface members are still reported
    m.net("g[0].x");
    m.net("busx.valid");
    let r = alone(&m.build());
    let nets: Vec<u32> = r.nets.iter().map(|i| i.net.0).collect();
    assert_eq!(nets, vec![5, 6]);
}

// ---------- connectivity: instances ----------

#[test]
fn child_connections_drive_and_read() {
    let l = leaf();
    let mut m = M::new("top");
    let a = m.net("a");
    let y = m.net("y");
    let u = m.inst("u", &l);
    m.b.connect(u, PortId(0), &[sl(a, 3, 0)]);
    m.b.connect(u, PortId(1), &[sl(y, 3, 0)]);
    let top = m.build();
    let r = known(&open(&[&l], &top), &top);
    assert_eq!(
        issues(&r),
        vec![
            (0, 3, 0, NetIssueKind::Undriven),
            (1, 3, 0, NetIssueKind::Unread)
        ]
    );
    assert!(r.open_pins.is_empty());
    // the child itself is clean
    let r = known(&open(&[&l], &top), &l);
    assert_eq!(r, ConnectivityReport::default());
}

#[test]
fn open_pins() {
    let l = leaf();
    let mut m = M::new("top");
    let a = m.net("a");
    m.full(a, RefRole::Write);
    m.inst("none", &l); // 0: both open
    let empty = m.inst("empty", &l); // 1: `.i()`, `.o()`
    m.b.connect(empty, PortId(0), &[]);
    let part = m.inst("part", &l); // 2: i[1:0] connected
    m.b.connect(part, PortId(0), &[sl(a, 1, 0)]);
    let tie = m.inst("tie", &l); // 3: `.i(4'b0)`; o stays open
    m.b.add_const_tie(tie, "i", "4'b0", Loc::NONE);
    let ptie = m.inst("ptie", &l); // 4: `.i({2'b0, a[1:0]})`, o connected
    m.b.connect(ptie, PortId(0), &[sl(a, 1, 0)]);
    m.b.add_const_tie(ptie, "i", "2'b0", Loc::NONE);
    m.b.connect(ptie, PortId(1), &[sl(a, 3, 0)]);
    let flag = m.inst("flag", &l); // 5: complex expressions
    for p in ["i", "o"] {
        m.b.add_connection_flag(flag, p, ConnFlagKind::ComplexExpr, "x", Loc::NONE);
    }
    let refd = m.inst("refd", &l); // 6: written but without slices
    m.pin(a, RefRole::PinIn, refd, "i");
    m.pin(a, RefRole::Opaque, refd, "o");
    m.ghost("g"); // 7: unresolved children never have open pins
    let top = m.build();
    let r = known(&open(&[&l], &top), &top);
    use PortDir::*;
    assert_eq!(
        pins(&r),
        vec![
            (0, 0, Input, 3, 0),
            (0, 1, Output, 3, 0),
            (1, 0, Input, 3, 0),
            (1, 1, Output, 3, 0),
            (2, 0, Input, 3, 2),
            (2, 1, Output, 3, 0),
            (3, 1, Output, 3, 0),
        ]
    );
}

#[test]
fn inout_ref_and_interface_child_pins_are_never_reported() {
    let mut c = M::new("c");
    c.port("io", PortDir::InOut);
    c.port("rf", PortDir::Ref);
    let ity = c.b.intern("bus_if");
    let ity = c.b.add_type(TypeDef::Interface {
        def: ity,
        modport: None,
    });
    let n = c.b.add_net("bus", ity, 1, NetKind::Port, Loc::NONE);
    c.b.add_port("bus", PortDir::Input, ity, n, Loc::NONE);
    let c = c.build();
    let mut m = M::new("top");
    let a = m.net("a");
    let b = m.net("b");
    let s = m.net("s");
    m.inst("open", &c);
    let u = m.inst("u", &c);
    m.b.connect(u, PortId(0), &[sl(a, 3, 0)]);
    m.b.connect(u, PortId(1), &[sl(b, 3, 0)]);
    m.b.connect(u, PortId(2), &[sl(s, 0, 0)]);
    m.pin(a, RefRole::PinInout, u, "io");
    m.pin(b, RefRole::PinIn, u, "rf");
    let o = m.b.pin_owner(u, "bus");
    m.r(s, 0, 0, RefRole::PinIn, o);
    let top = m.build();
    let r = known(&open(&[&c], &top), &top);
    assert!(r.open_pins.is_empty(), "{r:?}");
    // only the bits of `s` that touch no such pin remain
    assert_eq!(issues(&r), vec![(2, 3, 1, NetIssueKind::Unused)]);
}

#[test]
fn unresolved_and_flagged_connections_are_never_reported() {
    let l = leaf();
    let mut m = M::new("top");
    let by_name = m.net("by_name");
    let by_id = m.net("by_id");
    let in_ghost_expr = m.net("in_ghost_expr");
    let in_expr = m.net("in_expr");
    let dyn_slice = m.net("dyn_slice");
    let g = m.ghost("g");
    m.b.connect_unresolved(g, "p", Some(PortDir::Input), &[sl(by_name, 3, 0)]);
    m.pin(by_name, RefRole::PinIn, g, "p");
    m.b.connect(g, PortId(0), &[sl(by_id, 3, 0)]);
    m.pin(in_ghost_expr, RefRole::Read, g, "q");
    let u = m.inst("u", &l);
    m.b.add_connection_flag(u, "i", ConnFlagKind::ComplexExpr, "~x", Loc::NONE);
    m.pin(in_expr, RefRole::Read, u, "i");
    m.b.add_connection_flag(u, "o", ConnFlagKind::DynamicIndex, "v[k]", Loc::NONE);
    m.b.connect(u, PortId(1), &[sl(dyn_slice, 3, 0)]);
    let top = m.build();
    let r = known(&open(&[&l], &top), &top);
    assert_eq!(r, ConnectivityReport::default());
}

#[test]
fn without_reference_capture_connectivity_is_unknown() {
    let l = leaf();
    let mut b = ModuleDbBuilder::new("top");
    let t = b.scalar(4, false);
    let n = b.add_net("n", t, 4, NetKind::Wire, Loc::NONE);
    b.add_instance("u", resolved(&l), &[], "", Loc::NONE);
    // Even with some records, without the completeness call nothing is claimed.
    let s = b.span("f.sv", 1, 1, 1, 2);
    b.add_reference(n, 3, 0, RefRole::Decl, RefOwner::Decl, s);
    let top = b.build();
    let fx = open(&[&l], &top);
    assert_eq!(
        fx.d.connectivity(&top.key()).unwrap(),
        Connectivity::Unknown
    );
    let r = fx.d.references(&fx.top, n, None).unwrap();
    assert!(!r.is_complete());
    assert_eq!(r.groups[0].refs.len(), 1);
    // A complete, empty module is known and clean.
    let e = M::new("empty").build();
    assert_eq!(alone(&e), ConnectivityReport::default());
}

// ---------- references across the hierarchy ----------

/// mid: input `a`, output `z`; instance `u` of leaf between them.
fn mid(l: &ModuleDb) -> ModuleDb {
    let mut m = M::new("mid");
    let (_, a) = m.port("a", PortDir::Input);
    let (_, z) = m.port("z", PortDir::Output);
    let u = m.inst("u", l);
    m.b.connect(u, PortId(0), &[sl(a, 3, 0)]);
    m.b.connect(u, PortId(1), &[sl(z, 3, 0)]);
    m.full(a, RefRole::Decl);
    m.pin(a, RefRole::PinIn, u, "i");
    m.full(z, RefRole::Decl);
    m.pin(z, RefRole::PinOut, u, "o");
    m.build()
}

fn summary(d: &Design, r: &SignalRefs) -> Vec<String> {
    let mut v = Vec::new();
    for g in &r.groups {
        let db = d.module(&g.module).unwrap();
        let p = d.path_string(&g.hier).unwrap();
        for x in &g.refs {
            v.push(format!(
                "{p} {}[{}:{}] {:?} L{}",
                db.string(db.nets[x.net.idx()].name),
                x.msb,
                x.lsb,
                x.role,
                x.span.line
            ));
        }
    }
    v
}

#[test]
fn references_follow_the_signal_across_hierarchy() {
    let l = leaf();
    let m = mid(&l);
    let mut t = M::new("top");
    let x = t.net("x"); // 0
    let y = t.net("y"); // 1
    let w = t.net("w"); // 2: unrelated
    let u = t.inst("m", &m);
    t.b.connect(u, PortId(0), &[sl(x, 3, 0)]);
    t.b.connect(u, PortId(1), &[sl(y, 3, 0)]);
    t.r(x, 3, 0, RefRole::Write, RefOwner::Process(0));
    t.r(x, 1, 0, RefRole::Read, RefOwner::Assign(1));
    t.r(x, 3, 2, RefRole::Control, RefOwner::Process(2));
    t.pin(x, RefRole::PinIn, u, "a");
    t.pin(y, RefRole::PinOut, u, "z");
    t.full(w, RefRole::Read);
    let top = t.build();
    let fx = open(&[&l, &m], &top);

    // Downwards; `assign o = i` in leaf is not crossed, so `y` is not part of `x`.
    let r = fx.d.references(&fx.top, x, None).unwrap();
    assert!(r.is_complete());
    assert_eq!(
        summary(&fx.d, &r),
        vec![
            "top x[3:0] Write L1",
            "top x[1:0] Read L2",
            "top x[3:2] Control L3",
            "top x[3:0] PinIn L4",
            "top.m a[3:0] Decl L1",
            "top.m a[3:0] PinIn L2",
            "top.m.u i[3:0] Decl L1",
            "top.m.u i[3:0] Read L4",
        ]
    );
    // Upwards from the bottom gives the same set.
    let deep = fx.d.resolve("top.m.u").unwrap().hier;
    assert_eq!(fx.d.references(&deep, NetId(0), None).unwrap(), r);
    // Bit range filters the parent's uses.
    let r = fx.d.references(&deep, NetId(0), Some((0, 1))).unwrap();
    let s = summary(&fx.d, &r);
    assert!(s.contains(&"top x[1:0] Read L2".to_owned()), "{s:?}");
    assert!(!s.iter().any(|l| l.contains("Control")), "{s:?}");
    assert_eq!(r.groups[0].nets[0].bits, vec![(0, 1)]);
    // The output side.
    let r = fx.d.references(&fx.top, y, None).unwrap();
    assert_eq!(
        summary(&fx.d, &r),
        vec![
            "top y[3:0] PinOut L5",
            "top.m z[3:0] Decl L3",
            "top.m z[3:0] PinOut L4",
            "top.m.u o[3:0] Decl L2",
            "top.m.u o[3:0] Write L3",
        ]
    );
    // trace, by contrast, goes through the assign
    let t = fx.d.trace(&fx.top, x, None).unwrap();
    assert!(t.nets.iter().any(|n| n.hier == fx.top && n.net == y));
}

#[test]
fn references_follow_concatenation_slices() {
    let l = leaf();
    let mut t = M::new("top");
    let hi = t.net("hi");
    let lo = t.net("lo");
    let u = t.inst("u", &l);
    t.b.connect(u, PortId(0), &[sl(hi, 1, 0), sl(lo, 3, 2)]);
    t.pin(hi, RefRole::PinIn, u, "i");
    t.pin(lo, RefRole::PinIn, u, "i");
    let top = t.build();
    let fx = open(&[&l], &top);
    let deep = fx.d.resolve("top.u").unwrap().hier;
    // i[1:0] is lo[3:2]: `hi` is not involved
    let r = fx.d.references(&deep, NetId(0), Some((1, 0))).unwrap();
    assert_eq!(r.groups[0].refs.len(), 1);
    assert_eq!(r.groups[0].refs[0].net, lo);
    assert_eq!(r.groups[0].nets[0].bits, vec![(2, 3)]);
}

#[test]
fn net_reference_index() {
    let l = leaf();
    let fx = open(&[], &l);
    let ix = fx.d.module_index(&l.key()).unwrap();
    assert_eq!(ix.net_references(NetId(0)), &[0, 3]);
    assert_eq!(ix.net_references(NetId(1)), &[1, 2]);
}

// ---------- driver attribution ----------

/// One process (#0) drives `a` and `b`.
fn twin_driver(a: (u32, u32), b_bits: (u32, u32)) -> ModuleDb {
    let mut m = M::new("top");
    for (n, (msb, lsb)) in [("a", a), ("b", b_bits)] {
        let id = m.net(n);
        m.b.add_driver(id, DriverKind::Process, 0, msb, lsb);
    }
    m.build()
}

#[test]
fn driver_is_attributable_to_its_net() {
    let m = twin_driver((3, 0), (3, 0));
    let fx = open(&[], &m);
    let t = fx.d.trace(&fx.top, NetId(1), None).unwrap();
    assert_eq!(t.drivers.len(), 1);
    // Matching the endpoint against the driver table by kind/target/range is ambiguous ...
    let e = &t.drivers[0];
    assert_eq!(m.drivers.iter().filter(|d| d.target == 0).count(), 2);
    // ... the accessor names the traced net only.
    let s = fx.d.driver_sources(&t).unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!((s[0].net, s[0].msb, s[0].lsb), (NetId(1), 3, 0));
    assert!(s[0].belongs_to(e));
}

#[test]
fn merged_driver_endpoint_splits_back_into_nets() {
    // `assign` aliasing makes one trace reach a[1:0] and b[3:2] of the same process:
    // the endpoint is merged to [3:0] although neither net is driven on all of it.
    let mut m = M::new("top");
    let s = m.net("s");
    let a = m.net("a");
    let b = m.net("b");
    m.b.add_driver(a, DriverKind::Process, 0, 1, 0);
    m.b.add_driver(b, DriverKind::Process, 0, 3, 2);
    m.b.add_flow(
        &[sl(s, 3, 0)],
        &[sl(a, 3, 0), sl(b, 3, 0)],
        FlowKind::Assign,
        1,
    );
    let m = m.build();
    let fx = open(&[], &m);
    let t = fx.d.trace(&fx.top, s, None).unwrap();
    assert_eq!(t.drivers.len(), 1);
    assert_eq!((t.drivers[0].msb, t.drivers[0].lsb), (3, 0));
    let got: Vec<_> =
        fx.d.driver_sources(&t)
            .unwrap()
            .iter()
            .map(|x| {
                assert!(x.belongs_to(&t.drivers[0]));
                (x.net, x.msb, x.lsb)
            })
            .collect();
    assert_eq!(got, vec![(a, 1, 0), (b, 3, 2)]);
}

#[test]
fn driver_sources_keep_instances_apart() {
    let l = leaf();
    let mut t = M::new("top");
    let x = t.net("x");
    let y = t.net("y");
    for n in ["u0", "u1"] {
        let u = t.inst(n, &l);
        t.b.connect(u, PortId(0), &[sl(x, 3, 0)]);
        t.b.connect(u, PortId(1), &[sl(y, 3, 0)]);
    }
    let top = t.build();
    let fx = open(&[&l], &top);
    let tr = fx.d.trace(&fx.top, y, None).unwrap();
    let s = fx.d.driver_sources(&tr).unwrap();
    assert_eq!(s.len(), 2);
    for e in &tr.drivers {
        assert_eq!(s.iter().filter(|x| x.belongs_to(e)).count(), 1);
    }
}

// ---------- format ----------

#[test]
fn dump_prints_references_and_ties() {
    let l = leaf();
    let mut m = M::new("top");
    let a = m.net("a");
    let u = m.inst("u", &l);
    m.b.add_const_tie(u, "i", "'0", Loc::NONE);
    m.pin(a, RefRole::PinOut, u, "o");
    m.r(a, 1, 1, RefRole::Control, RefOwner::Process(2));
    let d = m.build().debug_dump();
    for line in [
        "(schema v4)",
        "tie i0.i ''0'",
        "refs complete",
        "ref n0[3:0] PinOut pin(i0.o) f.sv:1:1-1:5",
        "ref n0[1:1] Control Process(2) f.sv:2:1-2:5",
    ] {
        assert!(d.contains(line), "missing {line:?} in\n{d}");
    }
}

#[test]
fn schema_v3_rejected() {
    assert_eq!(SCHEMA_VERSION, 4);
    let l = leaf();
    let mut bytes = l.to_bytes().unwrap();
    bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
    assert!(matches!(
        ModuleDb::from_bytes(&bytes),
        Err(DbError::SchemaMismatch {
            found: 3,
            expected: 4
        })
    ));
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index.json");
    let mut idx = DesignIndex::new("t", &[("top", l.key())]);
    idx.schema_version = 3;
    idx.write_to(&index).unwrap();
    assert!(Design::open(&index).is_err());
}

const ROLES: [RefRole; 9] = [
    RefRole::Decl,
    RefRole::Write,
    RefRole::Read,
    RefRole::Control,
    RefRole::Sensitivity,
    RefRole::PinIn,
    RefRole::PinOut,
    RefRole::PinInout,
    RefRole::Opaque,
];

proptest! {
    #[test]
    fn references_roundtrip(
        refs in proptest::collection::vec(
            (0u32..4, 0u32..8, 0u32..8, 0usize..9, 0u8..6, any::<u32>(), "[a-z]{0,4}"), 0..40),
        ties in proptest::collection::vec(("[a-z]{0,4}", "[ -~]{0,8}"), 0..5),
        complete in any::<bool>(),
    ) {
        let mut b = ModuleDbBuilder::new("m");
        let t = b.scalar(8, false);
        for i in 0..4 {
            b.add_net(&format!("n{i}"), t, 8, NetKind::Wire, Loc::NONE);
        }
        let def_name = b.intern("G");
        let inst = b.add_instance("g", ChildRef::Unresolved { def_name }, &[], "", Loc::NONE);
        for (net, msb, lsb, role, owner, ord, s) in &refs {
            let owner = match owner {
                0 => RefOwner::Decl,
                1 => RefOwner::Assign(*ord),
                2 => RefOwner::Process(*ord),
                3 => RefOwner::Initial,
                4 => b.pin_owner(inst, s),
                _ => RefOwner::Other,
            };
            let span = b.span(s, *ord, 2, *ord, 9);
            b.add_reference(NetId(*net), *msb, *lsb, ROLES[*role], owner, span);
        }
        for (p, txt) in &ties {
            b.add_const_tie(inst, p, txt, Loc::NONE);
        }
        if complete {
            b.set_references_complete();
        }
        let m = b.build();
        let back = ModuleDb::from_bytes(&m.to_bytes().unwrap()).unwrap();
        prop_assert_eq!(&back, &m);
        prop_assert_eq!(back.references_complete, complete);
        prop_assert_eq!(back.references.len(), refs.len());
        for (r, x) in back.references.iter().zip(&refs) {
            prop_assert_eq!((r.net.0, r.msb, r.lsb, r.role), (x.0, x.1, x.2, ROLES[x.3]));
            prop_assert_eq!(back.string(r.span.file), x.6.as_str());
        }
        for (c, (p, txt)) in back.const_ties.iter().zip(&ties) {
            prop_assert_eq!(back.string(c.port), p.as_str());
            prop_assert_eq!(back.string(c.text), txt.as_str());
        }
        // queries never panic on arbitrary records, and issues stay inside the net
        let fx = open(&[], &m);
        for n in 0..4 {
            fx.d.references(&fx.top, NetId(n), None).unwrap();
        }
        match fx.d.connectivity(&m.key()).unwrap() {
            Connectivity::Unknown => prop_assert!(!complete),
            Connectivity::Known(rep) => {
                prop_assert!(complete);
                for i in rep.nets {
                    prop_assert!(i.lsb <= i.msb && i.msb < 8);
                }
            }
        }
    }

    /// Per-bit classification equals a naive bit-by-bit model.
    #[test]
    fn classification_matches_bit_model(
        refs in proptest::collection::vec((0u32..16, 0u32..16, 0usize..9), 0..12),
    ) {
        let mut b = ModuleDbBuilder::new("m");
        let t = b.scalar(16, false);
        let n = b.add_net("n", t, 16, NetKind::Wire, Loc::NONE);
        for (a, c, role) in &refs {
            let s = b.span("f", 1, 1, 1, 2);
            b.add_reference(n, *a, *c, ROLES[*role], RefOwner::Other, s);
        }
        b.set_references_complete();
        let m = b.build();
        let rep = alone(&m);
        for bit in 0..16u32 {
            let (mut d, mut r, mut h) = (false, false, false);
            for (a, c, role) in &refs {
                if bit < *a.min(c) || bit > *a.max(c) {
                    continue;
                }
                match ROLES[*role] {
                    RefRole::Decl => {}
                    RefRole::Write | RefRole::PinOut => d = true,
                    RefRole::PinInout | RefRole::Opaque => h = true,
                    _ => r = true,
                }
            }
            let want = match (h, d, r) {
                (true, ..) | (_, true, true) => None,
                (_, false, true) => Some(NetIssueKind::Undriven),
                (_, true, false) => Some(NetIssueKind::Unread),
                _ => Some(NetIssueKind::Unused),
            };
            let got: Vec<_> = rep.nets.iter().filter(|i| i.lsb <= bit && bit <= i.msb)
                .map(|i| i.kind).collect();
            prop_assert_eq!(got, want.into_iter().collect::<Vec<_>>(), "bit {}", bit);
        }
    }
}
