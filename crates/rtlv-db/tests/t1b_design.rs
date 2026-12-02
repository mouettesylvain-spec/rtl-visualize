use std::path::{Path, PathBuf};
use std::time::Instant;

use proptest::prelude::*;
use rtlv_db::*;
use std::collections::{BTreeSet, HashMap};

// ---------- helpers ----------

fn slice(net: NetId, msb: u32, lsb: u32) -> NetSlice {
    NetSlice { net, msb, lsb }
}

fn resolved(db: &ModuleDb) -> ChildRef {
    ChildRef::Resolved {
        key: db.key(),
        interface_hash: db.interface_hash(),
    }
}

/// Feed-through module: input `a` and output `y` are bound to the same net (so `a` reaches
/// `y`); the net also has an assign driver.
fn leaf(name: &str, w: u32) -> ModuleDb {
    let mut b = ModuleDbBuilder::new(name);
    b.set_source_hash(hash_source(name.as_bytes()));
    let t = b.scalar(w, false);
    let a = b.add_net("a", t, w, NetKind::Port, Loc::NONE);
    b.add_port("a", PortDir::Input, t, a, Loc::NONE);
    b.add_port("y", PortDir::Output, t, a, Loc::NONE);
    b.add_driver(a, DriverKind::Assign, 0, w - 1, 0);
    b.build()
}

/// mid: in[7:0] -> u0(leaf a<-in[3:0], y->out[3:0]), u1(leaf a<-in[7:4], y->out[7:4])
fn mid(l4: &ModuleDb) -> ModuleDb {
    let mut b = ModuleDbBuilder::new("mid");
    b.set_source_hash(hash_source(b"mid"));
    let t = b.scalar(8, false);
    let i = b.add_net("in", t, 8, NetKind::Port, Loc::NONE);
    let o = b.add_net("out", t, 8, NetKind::Port, Loc::NONE);
    b.add_port("in", PortDir::Input, t, i, Loc::NONE);
    b.add_port("out", PortDir::Output, t, o, Loc::NONE);
    let u0 = b.add_instance("u0", resolved(l4), &[], "", Loc::NONE);
    let u1 = b.add_instance("u1", resolved(l4), &[], "", Loc::NONE);
    b.connect(u0, PortId(0), &[slice(i, 3, 0)]);
    b.connect(u0, PortId(1), &[slice(o, 3, 0)]);
    b.connect(u1, PortId(0), &[slice(i, 7, 4)]);
    b.connect(u1, PortId(1), &[slice(o, 7, 4)]);
    b.build()
}

struct Fx {
    _dir: tempfile::TempDir,
    index: PathBuf,
}

fn write_design(dbs: &[&ModuleDb], root_name: &str, root: &ModuleDb) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    for d in dbs {
        d.write_to(module_file(dir.path(), &d.key())).unwrap();
    }
    root.write_to(module_file(dir.path(), &root.key())).unwrap();
    let index = dir.path().join("index.json");
    DesignIndex::new("test", &[(root_name, root.key())])
        .write_to(&index)
        .unwrap();
    Fx { _dir: dir, index }
}

/// top: x[7:0] -> m(mid) -> mo[7:0] -> {m2(mid) -> z[7:0], bb(unresolved) }
struct ThreeLevel {
    fx: Fx,
    top: ModuleDb,
}

fn three_level() -> ThreeLevel {
    let l = leaf("leaf", 4);
    let m = mid(&l);
    let mut b = ModuleDbBuilder::new("top");
    b.set_source_hash(hash_source(b"top"));
    let t = b.scalar(8, false);
    let x = b.add_net("x", t, 8, NetKind::Port, Loc::NONE);
    let z = b.add_net("z", t, 8, NetKind::Port, Loc::NONE);
    let mo = b.add_net("mo", t, 8, NetKind::Wire, Loc::NONE);
    b.add_port("x", PortDir::Input, t, x, Loc::NONE);
    b.add_port("z", PortDir::Output, t, z, Loc::NONE);
    let i1 = b.add_instance("m", resolved(&m), &[], "", Loc::NONE);
    let i2 = b.add_instance("m2", resolved(&m), &[], "", Loc::NONE);
    let bbn = b.intern("blackbox");
    let bb = b.add_instance(
        "bb",
        ChildRef::Unresolved { def_name: bbn },
        &[],
        "",
        Loc::NONE,
    );
    b.connect(i1, PortId(0), &[slice(x, 7, 0)]);
    b.connect(i1, PortId(1), &[slice(mo, 7, 0)]);
    b.connect(i2, PortId(0), &[slice(mo, 7, 0)]);
    b.connect(i2, PortId(1), &[slice(z, 7, 0)]);
    b.connect(bb, PortId(0), &[slice(mo, 7, 4)]);
    let top = b.build();
    let fx = write_design(&[&l, &m], "top", &top);
    ThreeLevel { fx, top }
}

fn pins(t: &[TraceEndpoint], d: &Design) -> BTreeSet<String> {
    t.iter()
        .map(|e| {
            let p = d.path_string(&e.hier).unwrap();
            match &e.kind {
                EndpointKind::InstancePin { inst, port } => {
                    format!("{p}#{}.{}[{}:{}]", inst.0, port.0, e.msb, e.lsb)
                }
                EndpointKind::RootPort(p2) => format!("{p}:port{}[{}:{}]", p2.0, e.msb, e.lsb),
                EndpointKind::Driver { kind, .. } => format!("{p}:{kind:?}[{}:{}]", e.msb, e.lsb),
                EndpointKind::Unresolved { inst, .. } => {
                    format!("{p}#{}?[{}:{}]", inst.0, e.msb, e.lsb)
                }
            }
        })
        .collect()
}

// ---------- tests ----------

#[test]
fn index_roundtrip_and_schema_mismatch() {
    let fx = three_level();
    let idx = DesignIndex::read(&fx.fx.index).unwrap();
    assert_eq!(idx.roots[0].name, "top");
    assert_eq!(ModuleKey::from_hex(&idx.roots[0].key), Some(fx.top.key()));
    let mut bad = idx.clone();
    bad.schema_version = 99;
    bad.write_to(&fx.fx.index).unwrap();
    assert!(matches!(
        Design::open(&fx.fx.index),
        Err(DesignError::Db(DbError::SchemaMismatch { found: 99, .. }))
    ));
    std::fs::write(&fx.fx.index, "{nope").unwrap();
    assert!(matches!(
        Design::open(&fx.fx.index),
        Err(DesignError::Index(_))
    ));
}

#[test]
fn link_three_levels_and_resolve() {
    let fx = three_level();
    let d = Design::open(&fx.fx.index).unwrap();
    assert_eq!(d.load_count(), 0, "open must not load modules");
    let r = d.resolve("top.m.u1").unwrap();
    assert_eq!(r.hier.insts.len(), 2);
    let Target::Module(k) = r.target else {
        panic!()
    };
    assert_eq!(d.module(&k).unwrap().def_name(), "leaf");
    assert_eq!(d.path_string(&r.hier).unwrap(), "top.m.u1");
    assert_eq!(d.load_count(), 3);
    // unresolved child
    let r = d.resolve("top.bb").unwrap();
    assert_eq!(
        r.target,
        Target::Unresolved {
            def_name: "blackbox".into()
        }
    );
    assert!(matches!(
        d.resolve("top.bb.x"),
        Err(DesignError::PathNotFound { .. })
    ));
    assert!(matches!(
        d.resolve("top.nope"),
        Err(DesignError::PathNotFound { .. })
    ));
    assert!(matches!(
        d.resolve("other"),
        Err(DesignError::NoSuchRoot(_))
    ));
    assert_eq!(d.resolve("top").unwrap().hier.insts.len(), 0);
}

#[test]
fn lazy_load_counts() {
    // top has two differently-typed children a (leaf4) and b (leaf8)
    let la = leaf("la", 4);
    let lb = leaf("lb", 8);
    let mut b = ModuleDbBuilder::new("top");
    b.set_source_hash(hash_source(b"top2"));
    b.add_instance("a", resolved(&la), &[], "", Loc::NONE);
    b.add_instance("b", resolved(&lb), &[], "", Loc::NONE);
    let top = b.build();
    let fx = write_design(&[&la, &lb], "top", &top);
    let d = Design::open(&fx.index).unwrap();
    assert_eq!(d.load_count(), 0);
    d.resolve("top").unwrap();
    assert_eq!(d.load_count(), 1);
    d.resolve("top.a").unwrap();
    assert_eq!(d.load_count(), 2);
    d.resolve("top.a").unwrap();
    d.resolve("top.a").unwrap();
    assert_eq!(d.load_count(), 2, "cached");
    assert_eq!(d.cached_count(), 2);
    // trace inside a child of top: loads nothing extra (b untouched)
    let r = d.resolve("top.a").unwrap();
    d.trace(&r.hier, NetId(0), None).unwrap();
    assert_eq!(d.load_count(), 2);
    d.resolve("top.b").unwrap();
    assert_eq!(d.load_count(), 3);
}

#[test]
fn missing_child_file_is_error() {
    let fx = three_level();
    let l = leaf("leaf", 4);
    std::fs::remove_file(module_file(fx.fx.index.parent().unwrap(), &l.key())).unwrap();
    let d = Design::open(&fx.fx.index).unwrap();
    assert!(matches!(
        d.resolve("top.m.u0"),
        Err(DesignError::Db(DbError::Io(_)))
    ));
}

#[test]
fn inverse_indices() {
    let fx = three_level();
    let d = Design::open(&fx.fx.index).unwrap();
    let ix = d.module_index(&fx.top.key()).unwrap();
    // net `mo` (id 2) is touched by m.out, m2.in, bb.p0
    assert_eq!(ix.net_connections(NetId(2)).len(), 3);
    let bb = ix
        .net_connections(NetId(2))
        .iter()
        .find(|c| c.conn == 4)
        .unwrap();
    assert_eq!(bb.offset, 0);
    assert_eq!(ix.net_ports(NetId(0)), &[PortId(0)]);
    assert_eq!(ix.inst_connections(InstId(0)).len(), 2);
    let s = ix.port_summary(PortId(1));
    assert_eq!((s.net, s.width, s.dir), (NetId(1), 8, PortDir::Output));
}

#[test]
fn trace_down_through_levels_with_bit_slices() {
    let fx = three_level();
    let d = Design::open(&fx.fx.index).unwrap();
    let top = d.resolve("top").unwrap().hier;
    // whole x
    let t = d.trace(&top, NetId(0), None).unwrap();
    let loads = pins(&t.loads, &d);
    // x -> m.in -> m.u0.a[3:0], m.u1.a[3:0]; m.out -> mo -> m2.in, bb; m2 leafs; z root output
    assert!(loads.contains("top.m#0.0[3:0]"), "{loads:?}");
    assert!(loads.contains("top.m#1.0[3:0]"));
    assert!(loads.contains("top:port1[7:0]"), "root output z is a load");
    // x only feeds m directly; leaf y's are driven by assigns and reach m2 through mo.
    assert!(loads.contains("top.m2#0.0[3:0]"));
    assert!(loads.contains("top.m2#1.0[3:0]"));
    assert!(loads.contains("top#0.0[7:0]"), "boundary pin of m itself");
    assert_eq!(t.unresolved.len(), 1);
    assert_eq!(
        (t.unresolved[0].lsb, t.unresolved[0].msb),
        (0, 3),
        "mo[7:4] feeds bb port bits 3:0"
    );
    assert!(
        t.drivers
            .iter()
            .any(|e| matches!(e.kind, EndpointKind::RootPort(_)))
    );
    assert_eq!(
        t.drivers
            .iter()
            .filter(|e| matches!(e.kind, EndpointKind::Driver { .. }))
            .count(),
        4,
        "leaf assigns of m.u0, m.u1, m2.u0, m2.u1"
    );

    // single bit slice x[5]: only m.u1.a bit 1 and downstream bit 5 of mo etc.
    let t = d.trace(&top, NetId(0), Some((5, 5))).unwrap();
    let loads = pins(&t.loads, &d);
    assert!(loads.contains("top.m#1.0[1:1]"), "{loads:?}");
    assert!(!loads.iter().any(|l| l.starts_with("top.m#0")), "{loads:?}");
    assert!(loads.contains("top:port1[5:5]"));
    // x[5] drives m.u1.y[1] (assign covers all) -> mo[5] -> bb port bit 1 (mo[7:4] -> bb[3:0])
    assert_eq!((t.unresolved[0].lsb, t.unresolved[0].msb), (1, 1));
}

#[test]
fn trace_from_inside_hierarchy_ascends() {
    let fx = three_level();
    let d = Design::open(&fx.fx.index).unwrap();
    // start at leaf m2.u0 net `a` (bits 3:0 of m2.in = mo[3:0])
    let r = d.resolve("top.m2.u0").unwrap();
    let t = d.trace(&r.hier, NetId(0), None).unwrap();
    let loads = pins(&t.loads, &d);
    assert!(loads.contains("top.m2#0.0[3:0]"), "{loads:?}");
    assert!(!loads.contains("top.m2#1.0[3:0]"));
    assert!(loads.contains("top:port1[3:0]"));
    assert!(t.unresolved.is_empty(), "bb sees mo[7:4], not mo[3:0]");
    // driver of mo[3:0] is m.u0.y assign
    assert!(
        t.drivers
            .iter()
            .any(|e| d.path_string(&e.hier).unwrap() == "top.m.u0"
                && matches!(e.kind, EndpointKind::Driver { .. }))
    );
    // trace from an unresolved start is an error, not a panic
    let bb = d.resolve("top.bb").unwrap();
    assert!(d.trace(&bb.hier, NetId(0), None).is_err());
}

#[test]
fn trace_terminates_on_aliased_loops() {
    // a net connected to itself through a child (in <- n, out -> n)
    let l = leaf("lp", 4);
    let mut b = ModuleDbBuilder::new("loopy");
    b.set_source_hash(hash_source(b"loopy"));
    let t = b.scalar(4, false);
    let n = b.add_net("n", t, 4, NetKind::Wire, Loc::NONE);
    let u = b.add_instance("u", resolved(&l), &[], "", Loc::NONE);
    b.connect(u, PortId(0), &[slice(n, 3, 0)]);
    b.connect(u, PortId(1), &[slice(n, 3, 0)]);
    let top = b.build();
    let fx = write_design(&[&l], "loopy", &top);
    let d = Design::open(&fx.index).unwrap();
    let tr = d
        .trace(&d.resolve("loopy").unwrap().hier, NetId(0), None)
        .unwrap();
    assert_eq!(tr.loads.len(), 1);
}

#[test]
fn trace_perf_1k_instances() {
    // chain of 1000 instances of `buf`, plus a 10x10x10 tree below `fan`
    let l = leaf("buf", 8);
    let mut c = ModuleDbBuilder::new("fan10");
    c.set_source_hash(hash_source(b"fan10"));
    let t = c.scalar(8, false);
    let ci = c.add_net("a", t, 8, NetKind::Port, Loc::NONE);
    let co = c.add_net("y", t, 8, NetKind::Port, Loc::NONE);
    c.add_port("a", PortDir::Input, t, ci, Loc::NONE);
    c.add_port("y", PortDir::Output, t, co, Loc::NONE);
    for k in 0..10 {
        let u = c.add_instance(&format!("b{k}"), resolved(&l), &[], "", Loc::NONE);
        c.connect(u, PortId(0), &[slice(ci, 7, 0)]);
        c.connect(u, PortId(1), &[slice(co, 7, 0)]);
    }
    let fan = c.build();

    let mut b = ModuleDbBuilder::new("chain");
    b.set_source_hash(hash_source(b"chain"));
    let t = b.scalar(8, false);
    let x = b.add_net("x", t, 8, NetKind::Port, Loc::NONE);
    b.add_port("x", PortDir::Input, t, x, Loc::NONE);
    let mut prev = x;
    for k in 0..1000 {
        let n = b.add_net(&format!("n{k}"), t, 8, NetKind::Wire, Loc::NONE);
        let u = b.add_instance(&format!("u{k}"), resolved(&l), &[], "", Loc::NONE);
        b.connect(u, PortId(0), &[slice(prev, 7, 0)]);
        b.connect(u, PortId(1), &[slice(n, 7, 0)]);
        prev = n;
    }
    for k in 0..10 {
        let u = b.add_instance(&format!("f{k}"), resolved(&fan), &[], "", Loc::NONE);
        b.connect(u, PortId(0), &[slice(prev, 7, 0)]);
        let n = b.add_net(&format!("fo{k}"), t, 8, NetKind::Wire, Loc::NONE);
        b.connect(u, PortId(1), &[slice(n, 7, 0)]);
    }
    let top = b.build();
    let fx = write_design(&[&l, &fan], "chain", &top);
    let d = Design::open(&fx.index).unwrap();
    let root = d.resolve("chain").unwrap().hier;
    let t0 = Instant::now();
    let tr = d.trace(&root, NetId(0), None).unwrap();
    let el = t0.elapsed();
    assert_eq!(
        tr.loads.len(),
        1000 + 10 + 10 * 10,
        "got {}",
        tr.loads.len()
    );
    assert!(el.as_millis() < 100, "trace took {el:?}");
    assert_eq!(d.load_count(), 3);
}

// ---------- property: trace == brute-force flatten ----------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const W: u32 = 4;

/// Connection spec: for a given instance port, MSB-first (net, msb, lsb) parts totalling W.
type Spec = Vec<(u32, u32, u32)>;

struct Gen {
    dbs: Vec<ModuleDb>,
    /// per module: instances (child module idx) and per instance the (in, out) specs
    insts: Vec<Vec<(usize, Spec, Spec)>>,
}

fn rand_spec(r: &mut Rng) -> Spec {
    let mut left = W;
    let mut v = Vec::new();
    while left > 0 {
        let len = 1 + r.below(left as u64) as u32;
        let net = r.below(4) as u32;
        let lsb = r.below((W - len + 1) as u64) as u32;
        v.push((net, lsb + len - 1, lsb));
        left -= len;
    }
    v
}

fn gen_design(seed: u64, levels: usize) -> Gen {
    let mut r = Rng(seed | 1);
    let mut dbs: Vec<ModuleDb> = Vec::new();
    let mut all_insts = Vec::new();
    for lvl in 0..levels {
        let name = format!("m{lvl}");
        let mut b = ModuleDbBuilder::new(&name);
        b.set_source_hash(hash_source(name.as_bytes()));
        let t = b.scalar(W, false);
        let i = b.add_net("i", t, W, NetKind::Port, Loc::NONE);
        let o = b.add_net("o", t, W, NetKind::Port, Loc::NONE);
        b.add_net("w0", t, W, NetKind::Wire, Loc::NONE);
        b.add_net("w1", t, W, NetKind::Wire, Loc::NONE);
        b.add_port("i", PortDir::Input, t, i, Loc::NONE);
        b.add_port("o", PortDir::Output, t, o, Loc::NONE);
        let mut insts = Vec::new();
        if lvl == 0 {
            b.add_driver(o, DriverKind::Assign, 0, W - 1, 0);
        } else {
            for k in 0..1 + r.below(3) {
                let c = r.below(lvl as u64) as usize;
                let (si, so) = (rand_spec(&mut r), rand_spec(&mut r));
                let id = b.add_instance(&format!("u{k}"), resolved(&dbs[c]), &[], "", Loc::NONE);
                for (port, spec) in [(0u32, &si), (1, &so)] {
                    let sl: Vec<NetSlice> = spec
                        .iter()
                        .map(|&(n, m, l)| slice(NetId(n), m, l))
                        .collect();
                    b.connect(id, PortId(port), &sl);
                }
                insts.push((c, si, so));
            }
        }
        dbs.push(b.build());
        all_insts.push(insts);
    }
    Gen {
        dbs,
        insts: all_insts,
    }
}

type Node = (Vec<u32>, u32, u32); // hier, net, bit

struct Uf {
    ids: HashMap<Node, usize>,
    parent: Vec<usize>,
}
impl Uf {
    fn id(&mut self, n: Node) -> usize {
        if let Some(&i) = self.ids.get(&n) {
            return i;
        }
        let i = self.parent.len();
        self.parent.push(i);
        self.ids.insert(n, i);
        i
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.parent[a] = b;
    }
}

type Pin = (Vec<u32>, u32, u32, u32); // parent hier, inst, port, bit

fn explode(g: &Gen, m: usize, hier: &[u32], uf: &mut Uf, pins: &mut Vec<(Pin, usize)>) {
    for (ii, (c, si, so)) in g.insts[m].iter().enumerate() {
        let mut child_h = hier.to_vec();
        child_h.push(ii as u32);
        for (port, spec) in [(0u32, si), (1u32, so)] {
            let mut pos = W;
            for &(net, msb, lsb) in spec {
                for sb in (lsb..=msb).rev() {
                    pos -= 1;
                    let pnode = uf.id((hier.to_vec(), net, sb));
                    let cnode = uf.id((child_h.clone(), port, pos));
                    uf.union(pnode, cnode);
                    if port == 0 {
                        pins.push(((hier.to_vec(), ii as u32, port, pos), pnode));
                    }
                }
            }
        }
        explode(g, *c, &child_h, uf, pins);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn trace_matches_bruteforce_flatten(seed in any::<u64>(), levels in 2usize..5) {
        let g = gen_design(seed, levels);
        let root = g.dbs.last().unwrap();
        let rm = levels - 1;
        let refs: Vec<&ModuleDb> = g.dbs.iter().collect();
        let fx = write_design(&refs[..rm], "top", root);
        let d = Design::open(&fx.index).unwrap();
        let top = d.resolve("top").unwrap().hier;

        let mut uf = Uf { ids: HashMap::new(), parent: vec![] };
        let mut bpins = Vec::new();
        explode(&g, rm, &[], &mut uf, &mut bpins);

        for net in 0..4u32 {
            for bit in 0..W {
                let start = uf.id((vec![], net, bit));
                let comp = uf.find(start);
                let mut want: BTreeSet<String> = BTreeSet::new();
                for (p, node) in bpins.clone() {
                    if uf.find(node) == comp {
                        want.insert(format!("{:?}#{}.{}.{}", p.0, p.1, p.2, p.3));
                    }
                }
                // root output port o (net 1) bits
                for ob in 0..W {
                    let n = uf.id((vec![], 1, ob));
                    if uf.find(n) == comp {
                        want.insert(format!("root.{ob}"));
                    }
                }
                let tr = d.trace(&top, NetId(net), Some((bit, bit))).unwrap();
                let mut got: BTreeSet<String> = BTreeSet::new();
                for e in &tr.loads {
                    for b in e.lsb..=e.msb {
                        match &e.kind {
                            EndpointKind::InstancePin { inst, port } => {
                                let h: Vec<u32> = e.hier.insts.iter().map(|i| i.0).collect();
                                got.insert(format!("{:?}#{}.{}.{}", h, inst.0, port.0, b));
                            }
                            EndpointKind::RootPort(_) => { got.insert(format!("root.{b}")); }
                            _ => {}
                        }
                    }
                }
                // brute force pins of child ports of kind input only (port 0) -- matches the
                // trace, which lists input pins; output pins never appear as loads.
                prop_assert_eq!(got, want);
            }
        }
    }
}

#[allow(dead_code)]
fn _unused(_: &Path) {}
