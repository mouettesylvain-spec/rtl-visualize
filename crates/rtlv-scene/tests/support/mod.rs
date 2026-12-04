//! Tiny designs built with the db builders for the connectivity tests (T24), and a textual
//! dump of a scene.
#![allow(dead_code)]

use std::fmt::Write;
use std::sync::Arc;

use rtlv_db::*;
use rtlv_heur::builtin_presets;
use rtlv_scene::*;

pub struct Fx {
    _dir: tempfile::TempDir,
    pub design: Arc<Design>,
}

impl Fx {
    pub fn new(modules: &[&ModuleDb]) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        for m in modules {
            m.write_to(module_file(dir.path(), &m.key())).unwrap();
        }
        let top = modules.last().unwrap();
        let index = dir.path().join("index.json");
        DesignIndex::new("test", &[(top.def_name(), top.key())])
            .write_to(&index)
            .unwrap();
        let design = Arc::new(Design::open(&index).unwrap());
        Fx { _dir: dir, design }
    }

    pub fn builder(&self) -> SceneBuilder {
        SceneBuilder::new(
            self.design.clone(),
            builtin_presets(),
            SceneOptions::default(),
        )
    }

    pub fn root(&self) -> HierPath {
        HierPath {
            root: self.design.roots()[0].1,
            insts: vec![],
        }
    }

    pub fn path(&self, p: &str) -> HierPath {
        self.design.resolve(p).unwrap().hier
    }
}

pub fn child(m: &ModuleDb) -> ChildRef {
    ChildRef::Resolved {
        key: m.key(),
        interface_hash: m.interface_hash(),
    }
}

pub fn slice(net: NetId, msb: u32, lsb: u32) -> [NetSlice; 1] {
    [NetSlice { net, msb, lsb }]
}

/// A module under construction.
pub struct M {
    pub b: ModuleDbBuilder,
    ord: u32,
    line: u32,
}

impl M {
    pub fn new(name: &str) -> M {
        let mut b = ModuleDbBuilder::new(name);
        b.set_source_hash(hash_source(name.as_bytes()));
        b.set_source(&format!("{name}.sv"), 1, 99);
        M { b, ord: 0, line: 1 }
    }

    fn loc(&mut self, file: &str) -> Loc {
        self.line += 1;
        self.b.loc(file, self.line, 3)
    }

    pub fn net(&mut self, name: &str, width: u32) -> NetId {
        let t = self.b.scalar(width, false);
        let loc = self.loc("m.sv");
        self.b.add_net(name, t, width, NetKind::Wire, loc)
    }

    pub fn port(&mut self, name: &str, dir: PortDir, width: u32) -> NetId {
        let t = self.b.scalar(width, false);
        let loc = self.loc("m.sv");
        let n = self.b.add_net(name, t, width, NetKind::Port, loc);
        self.b.add_port(name, dir, t, n, loc);
        n
    }

    pub fn inst(&mut self, name: &str, of: &ModuleDb) -> InstId {
        let loc = self.loc("m.sv");
        self.b.add_instance(name, child(of), &[], "", loc)
    }

    /// Connects all bits of `net` to port number `port`.
    pub fn wire(&mut self, inst: InstId, port: u32, net: NetId, width: u32) {
        self.b
            .connect(inst, PortId(port), &slice(net, width - 1, 0));
    }

    /// `assign dst[..] = src[..];`
    pub fn assign(&mut self, dst: (NetId, u32, u32), src: &[(NetId, u32, u32)]) {
        let ord = self.ord;
        self.ord += 1;
        let s: Vec<NetSlice> = src
            .iter()
            .map(|&(net, msb, lsb)| NetSlice { net, msb, lsb })
            .collect();
        self.b
            .add_driver(dst.0, DriverKind::Assign, ord, dst.1, dst.2);
        if !s.is_empty() {
            self.b
                .add_flow(&s, &slice(dst.0, dst.1, dst.2), FlowKind::Assign, ord);
        }
    }

    pub fn build(mut self, complete: bool) -> ModuleDb {
        if complete {
            self.b.set_references_complete();
        }
        self.b.build()
    }
}

/// `cell(input a, input [7:0] b, output y, output [7:0] z, inout io)`, internally clean.
pub fn cell(complete: bool) -> ModuleDb {
    let mut m = M::new("cell");
    let a = m.port("a", PortDir::Input, 1);
    let b = m.port("b", PortDir::Input, 8);
    let y = m.port("y", PortDir::Output, 1);
    let z = m.port("z", PortDir::Output, 8);
    m.port("io", PortDir::InOut, 1);
    m.assign((y, 0, 0), &[(a, 0, 0)]);
    m.assign((z, 7, 0), &[(b, 7, 0)]);
    m.build(complete)
}

/// One of everything:
/// `u0`: `a` open, `b` on the undriven `n_und`, `y` open, `z` on the unread `n_unr`.
/// `u1`: clean `a`/`y`, `b[7:4]` open, `z` on `n_z` (bits 7:4 unread), `io` on `n_io`.
/// `g`: unresolved. `n_free` unused, `l_und` undriven and `l_unr` unread by logic only.
/// Top: `in_unused` unread, `out_undriven[3:2]` undriven.
pub fn mixed(complete: bool) -> Fx {
    let leaf = cell(complete);
    let mut m = M::new("top");
    let in_ok = m.port("in_ok", PortDir::Input, 1);
    m.port("in_unused", PortDir::Input, 1);
    let out_ok = m.port("out_ok", PortDir::Output, 1);
    let out_u = m.port("out_undriven", PortDir::Output, 4);
    let pad = m.port("pad", PortDir::InOut, 1);
    let u0 = m.inst("u0", &leaf);
    let u1 = m.inst("u1", &leaf);
    let loc = m.b.loc("m.sv", 90, 3);
    let missing = m.b.intern("missing");
    let g = m.b.add_instance(
        "g",
        ChildRef::Unresolved { def_name: missing },
        &[],
        "",
        loc,
    );
    let n_und = m.net("n_und", 8);
    let n_unr = m.net("n_unr", 8);
    m.wire(u0, 1, n_und, 8);
    m.wire(u0, 3, n_unr, 8);
    m.wire(u1, 0, in_ok, 1);
    let half = m.net("half", 4);
    m.assign((half, 3, 0), &[(in_ok, 0, 0)]);
    m.wire(u1, 1, half, 4);
    m.wire(u1, 2, out_ok, 1);
    let n_z = m.net("n_z", 8);
    m.wire(u1, 3, n_z, 8);
    m.assign((out_u, 1, 0), &[(n_z, 3, 0)]);
    m.wire(u1, 4, pad, 1);
    let n_ghost = m.net("n_ghost", 1);
    m.b.connect_unresolved(g, "q", None, &slice(n_ghost, 0, 0));
    m.net("n_free", 4);
    let l_und = m.net("l_und", 1);
    let sink = m.port("sink", PortDir::Output, 1);
    m.assign((sink, 0, 0), &[(l_und, 0, 0)]);
    let l_unr = m.net("l_unr", 1);
    m.assign((l_unr, 0, 0), &[(in_ok, 0, 0)]);
    let top = m.build(complete);
    Fx::new(&[&leaf, &top])
}

/// `unused` internal nets nobody touches (the first `undriven` of them read by logic), ten
/// boundary inputs of which the last `idle_in` feed nothing, and ten outputs of which the last
/// `idle_out` are not driven. Nothing is wired, so each boundary side forms one group.
pub fn crowd(
    unused: usize,
    undriven: usize,
    idle_in: usize,
    idle_out: usize,
    complete: bool,
) -> Fx {
    let mut m = M::new("crowd");
    let ins: Vec<NetId> = (0..10)
        .map(|k| m.port(&format!("i{k}"), PortDir::Input, 1))
        .collect();
    let outs: Vec<NetId> = (0..10)
        .map(|k| m.port(&format!("o{k}"), PortDir::Output, 1))
        .collect();
    let busy: Vec<(NetId, u32, u32)> = ins[..10 - idle_in].iter().map(|&n| (n, 0, 0)).collect();
    for &o in &outs[..10 - idle_out] {
        match busy.is_empty() {
            true => m.assign((o, 0, 0), &[]),
            false => m.assign((o, 0, 0), &busy),
        }
    }
    let nets: Vec<NetId> = (0..unused)
        .map(|k| m.net(&format!("spare_net_{k}"), 1 + k as u32 % 3))
        .collect();
    if undriven > 0 {
        let all = m.port("q", PortDir::Output, 1);
        let src: Vec<(NetId, u32, u32)> = nets[..undriven]
            .iter()
            .enumerate()
            .map(|(k, &n)| (n, k as u32 % 3, 0))
            .collect();
        m.assign((all, 0, 0), &src);
    }
    let top = m.build(complete);
    Fx::new(&[&top])
}

const APB: [(&str, bool, u32); 7] = [
    ("psel", true, 1),
    ("penable", true, 1),
    ("pwrite", true, 1),
    ("paddr", true, 32),
    ("pwdata", true, 32),
    ("pready", false, 1),
    ("prdata", false, 32),
];

/// An APB master and slave wired up, except for `open` signals of the slave (and the nets
/// they would use).
pub fn apb(open: &[&str], complete: bool) -> Fx {
    let leaf = |name: &str, master: bool| {
        let mut m = M::new(name);
        let prefix = if master { "m_" } else { "s_" };
        let mut ins = Vec::new();
        let mut outs = Vec::new();
        for (sig, from_master, w) in APB {
            let dir = if from_master == master {
                PortDir::Output
            } else {
                PortDir::Input
            };
            let n = m.port(&format!("{prefix}{sig}"), dir, w);
            match dir {
                PortDir::Output => outs.push((n, w - 1, 0)),
                _ => ins.push((n, w - 1, 0)),
            }
        }
        for o in outs {
            m.assign(o, &ins);
        }
        m.build(complete)
    };
    let (mst, slv) = (leaf("mst", true), leaf("slv", false));
    let mut m = M::new("apbtop");
    let a = m.inst("m0", &mst);
    let s = m.inst("s0", &slv);
    for (k, (sig, _, w)) in APB.into_iter().enumerate() {
        let n = m.net(&format!("b_{sig}"), w);
        m.wire(a, k as u32, n, w);
        if !open.contains(&sig) {
            m.wire(s, k as u32, n, w);
        }
    }
    let top = m.build(complete);
    Fx::new(&[&mst, &slv, &top])
}

/// Six instances on a global `clk` / `rst_n` that nothing drives.
pub fn rails(complete: bool) -> Fx {
    let mut m = M::new("ff");
    let clk = m.port("clk", PortDir::Input, 1);
    let rst = m.port("rst_n", PortDir::Input, 1);
    let q = m.port("q", PortDir::Output, 1);
    m.assign((q, 0, 0), &[(clk, 0, 0), (rst, 0, 0)]);
    let ff = m.build(complete);
    let mut m = M::new("railtop");
    let clk = m.net("clk", 1);
    let rst = m.port("rst_n", PortDir::Input, 1);
    for k in 0..6 {
        let i = m.inst(&format!("f{k}"), &ff);
        m.wire(i, 0, clk, 1);
        m.wire(i, 1, rst, 1);
        let q = m.port(&format!("q{k}"), PortDir::Output, 1);
        m.wire(i, 2, q, 1);
    }
    let top = m.build(complete);
    Fx::new(&[&ff, &top])
}

/// `n` internal nets nobody touches next to two wired boxes.
pub fn spare(n: usize) -> Fx {
    let mut m = M::new("src");
    let y = m.port("y", PortDir::Output, 1);
    m.assign((y, 0, 0), &[]);
    let src = m.build(true);
    let mut m = M::new("dst");
    let a = m.port("a", PortDir::Input, 1);
    let q = m.port("q", PortDir::Output, 1);
    m.assign((q, 0, 0), &[(a, 0, 0)]);
    let dst = m.build(true);
    let mut m = M::new("sparetop");
    let q = m.port("q", PortDir::Output, 1);
    let a = m.inst("a", &src);
    let b = m.inst("b", &dst);
    let w = m.net("w", 1);
    m.wire(a, 0, w, 1);
    m.wire(b, 0, w, 1);
    m.wire(b, 1, q, 1);
    for k in 0..n {
        m.net(&format!("spare_{k:03}"), 4);
    }
    let top = m.build(true);
    Fx::new(&[&src, &dst, &top])
}

/// A module whose APB slave ports are boundary ports of which only `psel` is used inside,
/// instantiated twice by `twice`.
pub fn lazy_slave() -> Fx {
    let mut m = M::new("lazy");
    let mut psel = None;
    let mut outs = Vec::new();
    for (sig, from_master, w) in APB {
        let dir = if from_master {
            PortDir::Input
        } else {
            PortDir::Output
        };
        let n = m.port(&format!("s_{sig}"), dir, w);
        if sig == "psel" {
            psel = Some(n);
        } else if dir == PortDir::Output {
            outs.push((n, w));
        }
    }
    m.net("forgotten", 2);
    for (n, w) in outs {
        m.assign((n, w - 1, 0), &[(psel.unwrap(), 0, 0)]);
    }
    let lazy = m.build(true);
    let mut m = M::new("twice");
    m.inst("l0", &lazy);
    m.inst("l1", &lazy);
    let top = m.build(true);
    Fx::new(&[&lazy, &top])
}

/// Everything a scene draws and what its ids stand for (module keys left out).
pub fn dump(sc: &ModuleScene) -> String {
    let s = &sc.render_scene;
    let mut o = String::new();
    writeln!(o, "legible {:?}", s.legible_zoom).unwrap();
    for m in &s.modules {
        writeln!(o, "module {} {:?} {:?}", m.name, m.rect, m.child_w).unwrap();
    }
    for (i, it) in s.items.iter().enumerate() {
        let target = match sc.ids.get(rtlv_render::Id(i as u32)) {
            Some(IdTarget::Bundle {
                inst, key, members, ..
            }) => format!("Bundle {inst:?} {key} {members:?}"),
            other => format!("{other:?}"),
        };
        writeln!(
            o,
            "item {i} {:?} {} {:x} {target}",
            it.kind, it.name, it.key
        )
        .unwrap();
    }
    for r in &s.rects {
        writeln!(o, "{r:?}").unwrap();
    }
    for e in &s.edges {
        writeln!(o, "{e:?}").unwrap();
    }
    for t in &s.text_runs {
        writeln!(o, "{t:?}").unwrap();
    }
    o
}

/// The scenes the toggle-off goldens cover: `(name, dump)`.
pub fn golden_scenes(set: impl Fn(&SceneBuilder)) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, fx) in [
        ("mixed", mixed(true)),
        ("crowd", crowd(9, 2, 3, 4, true)),
        ("apb", apb(&["pwdata", "prdata"], true)),
        ("rails", rails(true)),
    ] {
        let b = fx.builder();
        set(&b);
        out.push((name.to_string(), dump(&b.build_root().unwrap())));
    }
    out
}
