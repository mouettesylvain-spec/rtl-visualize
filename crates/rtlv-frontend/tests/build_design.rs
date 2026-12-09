//! T2b: slang JSON -> ModuleDb. Slang-backed tests skip with a message if slang is absent;
//! the hand-written-AST tests always run.
use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

struct Built {
    _dir: tempfile::TempDir,
    out: DesignBuild,
    design: Design,
}

impl Built {
    fn root_db(&self) -> std::sync::Arc<ModuleDb> {
        self.design.module(&self.out.roots[0].1).unwrap()
    }
    fn dbs(&self) -> Vec<std::sync::Arc<ModuleDb>> {
        self.out
            .modules
            .iter()
            .map(|m| self.design.module(&m.key).unwrap())
            .collect()
    }
}

fn build_cfg(cfg: &SlangConfig) -> Built {
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(cfg, dir.path()).expect("build_design");
    let design = Design::open(&out.index_path).expect("open");
    Built {
        _dir: dir,
        out,
        design,
    }
}

fn build_fixture(files: &[&str], top: &str) -> Built {
    build_cfg(&SlangConfig {
        files: files.iter().map(|f| fixtures().join(f)).collect(),
        top: Some(top.into()),
        ..Default::default()
    })
}

fn mini_riscv_files() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(fixtures().join("mini_riscv"))
        .unwrap()
        .map(|e| format!("mini_riscv/{}", e.unwrap().file_name().to_string_lossy()))
        .filter(|n| n.ends_with(".sv"))
        .collect();
    v.sort();
    v
}

/// Build a small SV snippet (written to a tempdir) with the given top.
fn build_sv(src: &str, top: &str) -> Built {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("t.sv");
    std::fs::write(&f, src).unwrap();
    build_cfg(&SlangConfig {
        files: vec![f],
        top: Some(top.into()),
        ..Default::default()
    })
}

fn net_id(db: &ModuleDb, name: &str) -> NetId {
    NetId(
        db.nets
            .iter()
            .position(|n| db.string(n.name) == name)
            .unwrap_or_else(|| panic!("no net {name}")) as u32,
    )
}

fn inst_id(db: &ModuleDb, name: &str) -> InstId {
    InstId(
        db.instances
            .iter()
            .position(|n| db.string(n.name) == name)
            .unwrap_or_else(|| panic!("no instance {name}")) as u32,
    )
}

fn port_id(db: &ModuleDb, name: &str) -> PortId {
    PortId(
        db.ports
            .iter()
            .position(|n| db.string(n.name) == name)
            .unwrap_or_else(|| panic!("no port {name}")) as u32,
    )
}

/// Slices of `inst.port` (port looked up in the child module) as `(net name, msb, lsb)`.
fn conn(design: &Design, db: &ModuleDb, inst: &str, port: &str) -> Vec<(String, u32, u32)> {
    let i = inst_id(db, inst);
    let ChildRef::Resolved { key, .. } = db.instances[i.idx()].child else {
        panic!("{inst} is unresolved")
    };
    let child = design.module(&key).unwrap();
    let p = port_id(&child, port);
    let c = db
        .connections
        .iter()
        .find(|c| c.inst == i && c.child_port == p)
        .unwrap_or_else(|| panic!("no connection {inst}.{port}"));
    db.slices(c)
        .iter()
        .map(|s| {
            (
                db.string(db.nets[s.net.idx()].name).to_owned(),
                s.msb,
                s.lsb,
            )
        })
        .collect()
}

fn s(n: &str, msb: u32, lsb: u32) -> (String, u32, u32) {
    (n.to_owned(), msb, lsb)
}

fn db_by_name(b: &Built, def: &str) -> std::sync::Arc<ModuleDb> {
    b.dbs()
        .into_iter()
        .find(|d| d.def_name() == def)
        .unwrap_or_else(|| panic!("no module {def}"))
}

// ------------------------------------------------------------------ golden dumps

/// Stable rendering: key/interface hashes replaced by first-seen ordinals, paths made
/// relative, slang version removed.
fn normalize(dump: &str, hashes: &mut HashMap<String, usize>) -> String {
    let root = fixtures().display().to_string();
    let mut out = String::new();
    for line in dump.lines() {
        let mut l = line
            .replace(&root, "<fx>")
            .replace("../../tests/fixtures", "<fx>");
        if l.starts_with("source ")
            && let Some(i) = l.find(" slang ")
        {
            l.truncate(i);
        }
        // 64-hex-digit tokens -> H<n>
        let mut res = String::new();
        let bytes: Vec<char> = l.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            if i + 64 <= bytes.len() && bytes[i..i + 64].iter().all(|c| c.is_ascii_hexdigit()) {
                let h: String = bytes[i..i + 64].iter().collect();
                let n = hashes.len();
                let id = *hashes.entry(h).or_insert(n);
                res += &format!("H{id}");
                i += 64;
            } else {
                res.push(bytes[i]);
                i += 1;
            }
        }
        out += &res;
        out.push('\n');
    }
    out
}

fn golden_text(b: &Built) -> String {
    let mut hashes = HashMap::new();
    let mut out = String::new();
    for (db, m) in b.dbs().iter().zip(&b.out.modules) {
        out += &format!("##### {}\n", db.def_name());
        out += &normalize(&db.debug_dump(), &mut hashes);
        for it in &m.report.items {
            out += &format!(
                "REPORT {:?} inst={:?} port={:?} line={} {}\n",
                it.kind, it.inst, it.port, it.line, it.detail
            );
        }
    }
    out
}

macro_rules! golden {
    ($name:ident, $files:expr, $top:expr) => {
        #[test]
        fn $name() {
            if !have_slang() {
                return;
            }
            let files: Vec<String> = $files;
            let refs: Vec<&str> = files.iter().map(String::as_str).collect();
            let b = build_fixture(&refs, $top);
            insta::assert_snapshot!(golden_text(&b));
        }
    };
}

golden!(golden_hier, vec!["hier.sv".into()], "top");
golden!(
    golden_params_generates,
    vec!["params_generates/gen.sv".into()],
    "pg_top"
);
golden!(
    golden_packages_structs,
    vec![
        "packages_structs/pkg.sv".into(),
        "packages_structs/top.sv".into()
    ],
    "ps_top"
);
golden!(
    golden_interfaces_modports,
    vec!["interfaces_modports/ifc.sv".into()],
    "im_top"
);
golden!(
    golden_missing_child,
    vec!["missing_child/top.sv".into()],
    "mc_top"
);
golden!(golden_mini_riscv, mini_riscv_files(), "rv_top");
golden!(
    golden_iface_arrays,
    vec![
        "iface_arrays/ia_if.sv".into(),
        "iface_arrays/ia_leaf.sv".into(),
        "iface_arrays/ia_top.sv".into()
    ],
    "ia_top"
);

/// T49 (ADR-0014): members of sibling interface instances are `IfaceMember` nets used by
/// connections, assigns and processes; a trace from `din` reaches the leaf pins behind
/// them.
#[test]
fn iface_arrays_member_nets_and_trace() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(
        &[
            "iface_arrays/ia_if.sv",
            "iface_arrays/ia_leaf.sv",
            "iface_arrays/ia_top.sv",
        ],
        "ia_top",
    );
    let db = b.root_db();
    let member = |name: &str| {
        let n = &db.nets[net_id(&db, name).idx()];
        match n.kind {
            NetKind::IfaceMember { inst, member } => (
                db.string(db.instances[inst.idx()].name).to_owned(),
                db.string(member).to_owned(),
            ),
            k => panic!("{name}: {k:?}"),
        }
    };
    assert_eq!(member("x_if[1].data"), ("x_if[1]".into(), "data".into()));
    assert_eq!(member("bus_if.valid"), ("bus_if".into(), "valid".into()));
    assert_eq!(
        member("o_if.inner.valid"),
        ("o_if".into(), "inner.valid".into())
    );
    assert_eq!(
        member("grid_if[0][0].data"),
        ("grid_if[0][0]".into(), "data".into())
    );
    // port connections (input and output) to members; genvar index per generate block
    assert_eq!(
        conn(&b.design, &db, "u_bus", "d"),
        vec![s("bus_if.data", 7, 0)]
    );
    assert_eq!(
        conn(&b.design, &db, "u_bus", "q"),
        vec![s("grid_if[0][0].data", 7, 0)]
    );
    let gen_d = |gp: &str| {
        let i = db
            .instances
            .iter()
            .position(|i| db.string(i.gen_path) == gp)
            .unwrap();
        let c = db
            .connections
            .iter()
            .find(|c| c.inst.idx() == i && c.child_port.idx() == 1)
            .unwrap();
        db.slices(c)
            .iter()
            .map(|x| db.string(db.nets[x.net.idx()].name).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(gen_d("g[0].u_g[1]"), ["x_if[0].data"]);
    assert_eq!(gen_d("g[1].u_g[0]"), ["x_if[1].data"]);
    assert!(db.connection_flags.is_empty(), "{:?}", db.connection_flags);
    // trace din[5] -> bus_if.data -> u_bus.d
    let hier = b.design.resolve("ia_top").unwrap().hier;
    let t = b
        .design
        .trace(&hier, net_id(&db, "din"), Some((5, 5)))
        .unwrap();
    let pins: Vec<String> = t
        .loads
        .iter()
        .filter_map(|l| match &l.kind {
            EndpointKind::InstancePin { inst, .. } if l.hier.insts.is_empty() => {
                Some(db.string(db.instances[inst.idx()].name).to_owned())
            }
            _ => None,
        })
        .collect();
    for want in ["u_bus", "u_g[0]", "u_g[1]"] {
        assert!(pins.iter().any(|p| p == want), "{want}: {pins:?}");
    }
}

/// T48: every element of an instance array is an instance `name[idx]` (declared range
/// values, 2-D `name[i][j]`), gen_path per T1d, found by `Design::resolve`.
#[test]
fn iface_arrays_elements_named_and_resolved() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(
        &[
            "iface_arrays/ia_if.sv",
            "iface_arrays/ia_leaf.sv",
            "iface_arrays/ia_top.sv",
        ],
        "ia_top",
    );
    let db = b.root_db();
    let mut got: Vec<(String, String)> = db
        .instances
        .iter()
        .map(|i| {
            (
                db.string(i.name).to_owned(),
                db.string(i.gen_path).to_owned(),
            )
        })
        .collect();
    got.sort();
    let want: Vec<(String, String)> = [
        ("bus_if", ""),
        ("grid_if[0][0]", ""),
        ("grid_if[0][1]", ""),
        ("grid_if[0][2]", ""),
        ("grid_if[1][0]", ""),
        ("grid_if[1][1]", ""),
        ("grid_if[1][2]", ""),
        ("o_if", ""),
        ("u_bus", ""),
        ("u_g[0]", "g[0].u_g[0]"),
        ("u_g[0]", "g[1].u_g[0]"),
        ("u_g[1]", "g[0].u_g[1]"),
        ("u_g[1]", "g[1].u_g[1]"),
        ("u_leaf[0]", ""),
        ("u_leaf[1]", ""),
        ("u_leaf[2]", ""),
        ("x_if[0]", ""),
        ("x_if[1]", ""),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    assert_eq!(got, want);
    for p in [
        "ia_top.x_if[1]",
        "ia_top.x_if[0]",
        "ia_top.grid_if[1][2]",
        "ia_top.u_leaf[2]",
        "ia_top.g[1].u_g[0]",
    ] {
        b.design.resolve(p).unwrap_or_else(|e| panic!("{p}: {e:?}"));
    }
    // element k of `u_leaf [0:2]` drives `dout[k]` (`dout [0:2]`: element 2 is the low byte)
    assert_eq!(
        conn(&b.design, &db, "u_leaf[2]", "q"),
        vec![s("dout", 7, 0)]
    );
    assert_eq!(
        conn(&b.design, &db, "u_leaf[0]", "q"),
        vec![s("dout", 23, 16)]
    );
    for db in b.dbs() {
        for i in &db.instances {
            assert!(!db.string(i.name).is_empty(), "{}", db.def_name());
        }
    }
}

// ------------------------------------------------------------------ acceptance traces

#[test]
fn hier_trace_a3_to_leaf_d3_across_three_levels() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["hier.sv"], "top");
    assert_eq!(b.out.roots.len(), 1);
    assert_eq!(b.out.modules.len(), 3, "top, mid, leaf");
    let top = b.root_db();
    let a = net_id(&top, "a");
    let hier = b.design.resolve("top").unwrap().hier;
    let t = b.design.trace(&hier, a, Some((3, 3))).unwrap();
    // leaf pins d[3] of all three generated leaves live two levels down (top -> u_mid -> g[i].u)
    let mut leaf_pins = Vec::new();
    for l in &t.loads {
        if let EndpointKind::InstancePin { inst, port } = &l.kind
            && l.hier.insts.len() == 1
        {
            {
                let mid = b
                    .design
                    .module(&b.design.module_chain(&l.hier).unwrap()[1].unwrap())
                    .unwrap();
                let pname = {
                    // the pin's port belongs to the child module of `inst`
                    let ChildRef::Resolved { key, .. } = mid.instances[inst.idx()].child else {
                        panic!("unresolved")
                    };
                    let leaf = b.design.module(&key).unwrap();
                    leaf.string(leaf.ports[port.idx()].name).to_owned()
                };
                leaf_pins.push((
                    mid.string(mid.instances[inst.idx()].gen_path).to_owned(),
                    pname,
                    l.msb,
                    l.lsb,
                ));
            }
        }
    }
    assert!(
        leaf_pins.contains(&("g[0].u".into(), "d".into(), 3, 3)),
        "leaf pins: {leaf_pins:?}"
    );
    // the flop chain carries bit 3 on to the root output y[3]
    assert!(
        t.loads
            .iter()
            .any(|l| matches!(l.kind, EndpointKind::RootPort(p) if top.string(top.ports[p.idx()].name) == "y")
                && (l.lsb..=l.msb).contains(&3)),
        "{:#?}",
        t.loads
    );
    // not through flops: stops at the leaf register
    let t2 = b
        .design
        .trace_with(&hier, a, Some((3, 3)), TraceOptions { through_seq: false })
        .unwrap();
    assert!(
        !t2.loads
            .iter()
            .any(|l| matches!(l.kind, EndpointKind::RootPort(_)))
    );
}

#[test]
fn hier_dedup_bodies_all_get_connections() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["hier.sv"], "top");
    let mid = db_by_name(&b, "mid");
    // g[1].u and g[2].u are slang back-references; they must still be fully connected
    let gens: Vec<String> = mid
        .instances
        .iter()
        .map(|i| mid.string(i.gen_path).to_owned())
        .collect();
    assert_eq!(gens, ["g[0].u", "g[1].u", "g[2].u"]);
    assert_eq!(mid.connections.len(), 9, "3 instances x (clk, d, q)");
    // all three children are the same module
    assert!(mid.instances.windows(2).all(|w| w[0].child == w[1].child));
    // chain: leaf[i].d <- s[i], leaf[i].q -> s[i+1]; element 0 of s[0:3] is the MSB end
    // (instances all share the name `u`, so look at connection order)
    let slices: Vec<_> = mid.connections.iter().map(|c| mid.slices(c)[0]).collect();
    let d_of = |i: usize| (slices[3 * i + 1].msb, slices[3 * i + 1].lsb);
    let q_of = |i: usize| (slices[3 * i + 2].msb, slices[3 * i + 2].lsb);
    assert_eq!([d_of(0), d_of(1), d_of(2)], [(63, 48), (47, 32), (31, 16)]);
    assert_eq!([q_of(0), q_of(1), q_of(2)], [(47, 32), (31, 16), (15, 0)]);
}

#[test]
fn generate_array_chain_traced_end_to_end() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["params_generates/gen.sv"], "pg_top");
    let top = b.root_db();
    let hier = b.design.resolve("pg_top").unwrap().hier;
    let a = net_id(&top, "a");
    let t = b.design.trace(&hier, a, Some((0, 0))).unwrap();
    let y = |l: &TraceEndpoint| matches!(l.kind, EndpointKind::RootPort(p) if top.string(top.ports[p.idx()].name) == "y");
    assert!(
        t.loads.iter().any(|l| y(l) && l.lsb == 0),
        "a[0] must reach y[0] through the generate chain: {:#?}",
        t.loads
    );
    // a[3:0] also feeds the small instance that drives z
    assert!(t.loads.iter().any(|l| matches!(l.kind, EndpointKind::RootPort(p) if top.string(top.ports[p.idx()].name) == "z")));
    // the trace descended through generate-path instances
    assert!(
        t.nets.iter().any(|n| n.hier.insts.len() >= 3),
        "{:?}",
        t.nets.len()
    );
    // NOTE: Design::resolve cannot address generate instances yet (see handoffs/T2b-proposal.md);
    // `u_grid` itself (not in a generate) resolves.
    assert_eq!(
        b.design.resolve("pg_top.u_grid").unwrap().hier.insts.len(),
        1
    );
}

#[test]
fn build_design_writes_index_and_one_file_per_module() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["params_generates/gen.sv"], "pg_top");
    let n_files = std::fs::read_dir(b._dir.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "rtlvdb")
        })
        .count();
    assert_eq!(n_files, b.out.modules.len());
    assert!(b.out.modules.len() >= 6);
    let idx = DesignIndex::read(&b.out.index_path).unwrap();
    assert_eq!(idx.roots.len(), 1);
    assert_eq!(idx.roots[0].name, "pg_top");
    // distinct specializations of one definition have distinct keys
    let cells: Vec<_> = b
        .dbs()
        .into_iter()
        .filter(|d| d.def_name() == "pg_cell")
        .collect();
    assert_eq!(cells.len(), 3, "(W=8,INV=0), (W=8,INV=1), (W=4,INV=0)");
    assert_ne!(cells[0].key(), cells[1].key());
    assert_ne!(cells[0].key(), cells[2].key());
}

#[test]
fn params_types_and_override_flags() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["params_generates/gen.sv"], "pg_top");
    let top = b.root_db();
    let lp = &top.params[0];
    assert_eq!(top.string(lp.name), "LP");
    assert_eq!(lp.kind, ParamKind::LocalParam);
    let grid = b
        .dbs()
        .into_iter()
        .find(|d| d.def_name() == "pg_grid" && d.string(d.params[0].value_str) == "2")
        .unwrap();
    assert!(
        grid.params
            .iter()
            .all(|p| p.kind == ParamKind::Param && p.is_overridden)
    );
    let ovr: Vec<_> = top.instances[0]
        .params_override
        .iter()
        .map(|o| (top.string(o.name), top.string(o.value_str)))
        .collect();
    assert_eq!(ovr, [("ROWS", "2"), ("COLS", "2"), ("W", "8")]);
    assert_eq!(top.string(top.instances[0].gen_path), "");
    let row = b
        .dbs()
        .into_iter()
        .find(|d| d.def_name() == "pg_grid")
        .unwrap();
    let gp: Vec<_> = row
        .instances
        .iter()
        .map(|i| row.string(i.gen_path).to_owned())
        .collect();
    assert_eq!(gp, ["row[0].first.u_row", "row[1].rest.rep[0].u_row"]);
}

// ------------------------------------------------------------------ expression kinds

const KINDS: &str = r#"
module c(input logic [7:0] x, input logic [3:0] n, input logic b, output logic [7:0] y);
endmodule
module t(input logic [15:0] a, input logic [3:0] i, input logic p, input logic [3:0] q, output logic [7:0] o);
  typedef struct packed { logic [3:0] hi; logic [3:0] lo; } s_t;
  s_t s;
  logic [7:0] arr [4];
  logic [7:0] w1, w2, w3, w4, w5, w6, w7;
  assign s = a[7:0];
  // NamedValue / RangeSelect / ElementSelect / Concatenation / Replication / member select
  c u_named  (.x(w1), .n(a[3:0]),   .b(a[9]),     .y(w2));
  c u_range  (.x(a[15:8]), .n(a[7:4]), .b(p),    .y(w3));
  c u_up     (.x(a[2 +: 8]), .n(a[15 -: 4]), .b(p), .y(w4));
  c u_cat    (.x({a[3:0], q}), .n({p, a[2:0]}), .b(p), .y(w5));
  c u_rep    (.x({2{q}}), .n({4{p}}), .b(p), .y());
  c u_arr    (.x(arr[2]), .n(arr[1][3:0]), .b(arr[0][7]), .y(arr[3]));
  c u_struct (.x({s.hi, s.lo}), .n(s.lo), .b(s.hi[0]), .y(w6));
  c u_dyn    (.x(arr[i]), .n(a[3:0]), .b(p), .y(w7));
  c u_lead   (.x({1'b0, a[6:0]}), .n(q), .b(p), .y());
  c u_cplx   (.x(a[7:0] & a[15:8]), .n(q), .b(p), .y());
  c u_mid    (.x({a[3:0], 4'hF}), .n(q), .b(p), .y());
  assign o = w1 | w2 | w3 | w4 | w5 | w6 | w7;
endmodule
"#;

#[test]
fn slices_per_expression_kind() {
    if !have_slang() {
        return;
    }
    let b = build_sv(KINDS, "t");
    let db = b.root_db();
    assert_eq!(conn(&b.design, &db, "u_named", "x"), [s("w1", 7, 0)]);
    assert_eq!(conn(&b.design, &db, "u_named", "n"), [s("a", 3, 0)]);
    assert_eq!(conn(&b.design, &db, "u_named", "b"), [s("a", 9, 9)]);
    assert_eq!(conn(&b.design, &db, "u_range", "x"), [s("a", 15, 8)]);
    assert_eq!(conn(&b.design, &db, "u_up", "x"), [s("a", 9, 2)]);
    assert_eq!(conn(&b.design, &db, "u_up", "n"), [s("a", 15, 12)]);
    // concatenation is MSB-first
    assert_eq!(
        conn(&b.design, &db, "u_cat", "x"),
        [s("a", 3, 0), s("q", 3, 0)]
    );
    assert_eq!(
        conn(&b.design, &db, "u_cat", "n"),
        [s("p", 0, 0), s("a", 2, 0)]
    );
    // replication repeats the operand
    assert_eq!(
        conn(&b.design, &db, "u_rep", "x"),
        [s("q", 3, 0), s("q", 3, 0)]
    );
    assert_eq!(conn(&b.design, &db, "u_rep", "n").len(), 4);
    // unpacked array elements: [0:3] puts element 0 at the MSB end
    assert_eq!(conn(&b.design, &db, "u_arr", "x"), [s("arr", 15, 8)]);
    assert_eq!(conn(&b.design, &db, "u_arr", "n"), [s("arr", 19, 16)]);
    assert_eq!(conn(&b.design, &db, "u_arr", "b"), [s("arr", 31, 31)]);
    assert_eq!(conn(&b.design, &db, "u_arr", "y"), [s("arr", 7, 0)]);
    // struct member select: hi = [7:4], lo = [3:0]
    assert_eq!(
        conn(&b.design, &db, "u_struct", "x"),
        [s("s", 7, 4), s("s", 3, 0)]
    );
    assert_eq!(conn(&b.design, &db, "u_struct", "n"), [s("s", 3, 0)]);
    assert_eq!(conn(&b.design, &db, "u_struct", "b"), [s("s", 4, 4)]);
    // leading constant bits are dropped (they sit above the net bits)
    assert_eq!(conn(&b.design, &db, "u_lead", "x"), [s("a", 6, 0)]);
}

#[test]
fn dynamic_and_complex_expressions_are_flagged_not_silent() {
    if !have_slang() {
        return;
    }
    let b = build_sv(KINDS, "t");
    let db = b.root_db();
    let rep = &b
        .out
        .modules
        .iter()
        .find(|m| m.report.module == "t")
        .unwrap()
        .report;
    // dynamic index: whole array, flagged
    assert_eq!(conn(&b.design, &db, "u_dyn", "x"), [s("arr", 31, 0)]);
    assert!(rep.items.iter().any(|i| i.kind == ReportKind::DynamicIndex));
    // binary op: empty slices + ComplexExpr naming instance and port
    assert!(conn(&b.design, &db, "u_cplx", "x").is_empty());
    assert!(rep.items.iter().any(|i| i.kind == ReportKind::ComplexExpr
        && i.inst.as_deref() == Some("u_cplx")
        && i.port.as_deref() == Some("x")
        && i.detail.contains("BinaryOp")));
    // constant in the middle of a concatenation cannot be expressed: flagged
    assert!(conn(&b.design, &db, "u_mid", "x").is_empty());
    assert!(
        rep.items
            .iter()
            .any(|i| i.kind == ReportKind::ComplexExpr && i.inst.as_deref() == Some("u_mid"))
    );
    // everything else is clean
    assert_eq!(rep.count(ReportKind::ComplexExpr), 2);
}

#[test]
fn flows_and_drivers_from_assign_and_processes() {
    if !have_slang() {
        return;
    }
    let src = r#"
module t(input logic clk, input logic [7:0] a, input logic [7:0] b, input logic sel, output logic [7:0] y, output logic [7:0] z, output logic [3:0] hi);
  logic [7:0] r;
  assign y = a & b;
  assign hi = a[7:4];
  always_ff @(posedge clk) r <= sel ? a : b;
  always_comb begin
    z = 8'h0;
    if (sel) z = r;
  end
endmodule
"#;
    let b = build_sv(src, "t");
    let db = b.root_db();
    type Fl = (FlowKind, (u32, u32), (u32, u32));
    let flows = |from: &str, to: &str| -> Vec<Fl> {
        db.flows_from(net_id(&db, from))
            .iter()
            .filter(|e| e.dst.net == net_id(&db, to))
            .map(|e| (e.kind, (e.src.msb, e.src.lsb), (e.dst.msb, e.dst.lsb)))
            .collect()
    };
    assert_eq!(flows("a", "y"), [(FlowKind::Assign, (7, 0), (7, 0))]);
    assert_eq!(flows("b", "y"), [(FlowKind::Assign, (7, 0), (7, 0))]);
    assert_eq!(flows("a", "hi"), [(FlowKind::Assign, (7, 4), (3, 0))]);
    assert_eq!(flows("a", "r"), [(FlowKind::ProcessSeq, (7, 0), (7, 0))]);
    assert_eq!(
        flows("sel", "r").len(),
        1,
        "ternary condition is a dependency"
    );
    assert_eq!(flows("r", "z"), [(FlowKind::ProcessComb, (7, 0), (7, 0))]);
    assert_eq!(flows("sel", "z").len(), 1, "if condition is a dependency");
    // clock is not a data dependency
    assert!(flows("clk", "r").is_empty());
    // drivers: input ports, assigns and processes
    let kinds = |n: &str| {
        db.drivers_of(net_id(&db, n))
            .iter()
            .map(|d| d.kind)
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds("a"), [DriverKind::Port]);
    assert_eq!(kinds("y"), [DriverKind::Assign]);
    assert_eq!(kinds("r"), [DriverKind::Process]);
    assert_eq!(
        kinds("z"),
        [DriverKind::Process],
        "same process/range recorded once"
    );
}

#[test]
fn instance_outputs_register_drivers() {
    if !have_slang() {
        return;
    }
    let b = build_sv(KINDS, "t");
    let db = b.root_db();
    let w2 = db.drivers_of(net_id(&db, "w2"));
    assert_eq!(w2.len(), 1);
    assert_eq!(w2[0].kind, DriverKind::InstanceOutput);
    assert_eq!(w2[0].target, inst_id(&db, "u_named").0);
}

#[test]
fn interface_ports_become_flagged_connections() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["interfaces_modports/ifc.sv"], "im_top");
    let top = b.root_db();
    assert!(conn(&b.design, &top, "u_m0", "bus").is_empty());
    let rep = &b
        .out
        .modules
        .iter()
        .find(|m| m.report.module == "im_top")
        .unwrap()
        .report;
    assert_eq!(rep.count(ReportKind::InterfaceConnection), 5);
    let master = db_by_name(&b, "im_master");
    assert!(matches!(
        master.types[master.ports[0].ty.idx()],
        TypeDef::Interface { .. }
    ));
    // bus.req etc. are modelled as nets of the module
    net_id(&master, "bus.req");
    net_id(&master, "bus.addr");
    assert!(b.dbs().iter().filter(|d| d.def_name() == "im_bus").count() == 2);
}

#[test]
fn missing_child_is_unresolved_and_reported() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["missing_child/top.sv"], "mc_top");
    let top = b.root_db();
    let g = &top.instances[inst_id(&top, "u_ghost").idx()];
    let ChildRef::Unresolved { def_name } = g.child else {
        panic!("expected unresolved")
    };
    assert_eq!(top.string(def_name), "mc_ghost");
    assert!(matches!(
        top.instances[inst_id(&top, "u_ok").idx()].child,
        ChildRef::Resolved { .. }
    ));
    let rep = &b
        .out
        .modules
        .iter()
        .find(|m| m.report.module == "mc_top")
        .unwrap()
        .report;
    assert_eq!(rep.count(ReportKind::UnresolvedInstance), 1);
}

#[test]
fn packages_structs_types() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(
        &["packages_structs/pkg.sv", "packages_structs/top.sv"],
        "ps_top",
    );
    let top = b.root_db();
    let req_i = &top.ports[port_id(&top, "req_i").idx()];
    let TypeDef::PackedStruct { fields } = &top.types[req_i.ty.idx()] else {
        panic!("req_t must be a packed struct")
    };
    let names: Vec<_> = fields
        .iter()
        .map(|f| (top.string(f.name), f.msb, f.lsb))
        .collect();
    assert_eq!(
        names,
        [("op", 18, 17), ("a", 16, 9), ("b", 8, 1), ("valid", 0, 0)]
    );
    assert!(matches!(
        top.types[fields[0].ty.idx()],
        TypeDef::Enum { .. }
    ));
    assert_eq!(top.nets[net_id(&top, "req_i").idx()].width, 19);
    // unpacked array of structs: 4 * 19 bits
    assert_eq!(top.nets[net_id(&top, "req_q").idx()].width, 76);
    let TypeDef::UnpackedArray { len, .. } =
        top.types[top.nets[net_id(&top, "nibs").idx()].ty.idx()]
    else {
        panic!()
    };
    assert_eq!(len, 4);
    // field select inside generate: nibs[g] = req_q[g].a[3:0]
    let alu = db_by_name(&b, "ps_alu");
    assert_eq!(conn(&b.design, &top, "u_alu", "req"), [s("req_q", 18, 0)]);
    assert!(!alu.flow_edges.is_empty());
}

#[test]
fn mini_riscv_builds_and_links() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(
        &mini_riscv_files()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "rv_top",
    );
    let names: Vec<String> = b.dbs().iter().map(|d| d.def_name().to_owned()).collect();
    for m in [
        "rv_top",
        "rv_core",
        "rv_alu",
        "rv_csr",
        "rv_regfile",
        "rv_apb_gpio",
    ] {
        assert!(names.iter().any(|n| n == m), "{m} missing from {names:?}");
    }
    // every Resolved child key exists as a module in the design
    let keys: std::collections::HashSet<_> = b.out.modules.iter().map(|m| m.key).collect();
    for d in b.dbs() {
        for i in &d.instances {
            if let ChildRef::Resolved { key, .. } = i.child {
                assert!(keys.contains(&key));
            }
        }
    }
}

#[test]
fn build_module_alone_matches_design_build() {
    if !have_slang() {
        return;
    }
    let cfg = SlangConfig {
        files: vec![fixtures().join("hier.sv")],
        top: Some("top".into()),
        ..Default::default()
    };
    let ast = SlangRunner::locate().unwrap().run_ast_json(&cfg).unwrap();
    let d = discover_ast(&ast);
    let leaf = d.modules.iter().find(|m| m.def_name == "leaf").unwrap();
    let db = build_module(&ast, leaf).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = build_design_from_ast(&ast, dir.path()).unwrap();
    assert!(out.modules.iter().any(|m| m.key == db.key()));
    // a spec that does not exist is an error, not a panic
    let bogus = ModuleSpec {
        def_name: "nope".into(),
        params: vec![],
        source_file: String::new(),
        line: 0,
    };
    assert!(matches!(
        build_module(&ast, &bogus),
        Err(FrontendError::Build(_))
    ));
}

#[test]
fn slang_errors_are_surfaced() {
    if !have_slang() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let cfg = SlangConfig {
        files: vec![fixtures().join("errors/syntax_bad_token.sv")],
        ..Default::default()
    };
    assert!(matches!(
        build_design(&cfg, dir.path()),
        Err(FrontendError::Slang { .. })
    ));
}

// ------------------------------------------------------------------ slang-free tests

/// Hand-written AST in slang's JSON shape: top instantiates `leaf` twice (second body is a
/// back-reference), with a bit-select connection and an output connection.
const MINI_AST: &str = r#"{
 "design": {"name": "$root", "kind": "Root", "members": [
  {"name": "top", "kind": "Instance", "addr": 1, "source_file": "mini.sv", "source_line": 5,
   "body": {"name": "top", "kind": "InstanceBody", "addr": 2, "source_file": "mini.sv", "source_line": 5, "members": [
     {"name": "a", "kind": "Port", "type": "logic[7:0]", "direction": "In", "internalSymbol": "10 a"},
     {"name": "a", "kind": "Net", "addr": 10, "type": "logic[7:0]"},
     {"name": "y", "kind": "Port", "type": "logic[7:0]", "direction": "Out", "internalSymbol": "11 y"},
     {"name": "y", "kind": "Variable", "addr": 11, "type": "logic[7:0]"},
     {"name": "m", "kind": "Variable", "addr": 12, "type": "logic[7:0]"},
     {"name": "u0", "kind": "Instance", "addr": 20,
      "body": {"name": "leaf", "kind": "InstanceBody", "addr": 30, "source_file": "mini.sv", "source_line": 1, "members": [
         {"name": "i", "kind": "Port", "type": "logic[3:0]", "direction": "In", "internalSymbol": "31 i"},
         {"name": "i", "kind": "Net", "addr": 31, "type": "logic[3:0]"},
         {"name": "o", "kind": "Port", "type": "logic[3:0]", "direction": "Out", "internalSymbol": "32 o"},
         {"name": "o", "kind": "Variable", "addr": 32, "type": "logic[3:0]"},
         {"name": "", "kind": "ContinuousAssign", "assignment": {"kind": "Assignment",
            "left": {"kind": "NamedValue", "symbol": "32 o", "type": "logic[3:0]"},
            "right": {"kind": "NamedValue", "symbol": "31 i", "type": "logic[3:0]"}}}
      ]},
      "connections": [
        {"port": {"name": "i", "kind": "Port", "direction": "In"}, "expr": {"kind": "RangeSelect", "selectionKind": "Simple",
           "value": {"kind": "NamedValue", "symbol": "10 a", "type": "logic[7:0]"},
           "left": {"kind": "IntegerLiteral", "constant": "7"}, "right": {"kind": "IntegerLiteral", "constant": "4"}}},
        {"port": {"name": "o", "kind": "Port", "direction": "Out"}, "expr": {"kind": "Assignment",
           "left": {"kind": "RangeSelect", "selectionKind": "Simple", "value": {"kind": "NamedValue", "symbol": "12 m", "type": "logic[7:0]"},
                    "left": {"kind": "IntegerLiteral", "constant": "7"}, "right": {"kind": "IntegerLiteral", "constant": "4"}},
           "right": {"kind": "EmptyArgument"}}}
      ]},
     {"name": "u1", "kind": "Instance", "addr": 21, "body": "30 leaf",
      "connections": [
        {"port": {"name": "i", "kind": "Port", "direction": "In"}, "expr": {"kind": "RangeSelect", "selectionKind": "Simple",
           "value": {"kind": "NamedValue", "symbol": "10 a", "type": "logic[7:0]"},
           "left": {"kind": "IntegerLiteral", "constant": "3"}, "right": {"kind": "IntegerLiteral", "constant": "0"}}},
        {"port": {"name": "o", "kind": "Port", "direction": "Out"}, "expr": {"kind": "Assignment",
           "left": {"kind": "RangeSelect", "selectionKind": "Simple", "value": {"kind": "NamedValue", "symbol": "12 m", "type": "logic[7:0]"},
                    "left": {"kind": "IntegerLiteral", "constant": "3"}, "right": {"kind": "IntegerLiteral", "constant": "0"}},
           "right": {"kind": "EmptyArgument"}}}
      ]},
     {"name": "", "kind": "ContinuousAssign", "assignment": {"kind": "Assignment",
        "left": {"kind": "NamedValue", "symbol": "11 y", "type": "logic[7:0]"},
        "right": {"kind": "NamedValue", "symbol": "12 m", "type": "logic[7:0]"}}}
   ]}}
 ]},
 "definitions": []
}"#;

fn mini() -> AstJson {
    serde_json::from_str(MINI_AST).unwrap()
}

#[test]
fn hand_written_ast_with_back_reference_builds() {
    let ast = mini();
    let d = discover_ast(&ast);
    assert_eq!(d.modules.len(), 2);
    let dir = tempfile::tempdir().unwrap();
    let out = build_design_from_ast(&ast, dir.path()).unwrap();
    let design = Design::open(&out.index_path).unwrap();
    let top = design.module(&out.roots[0].1).unwrap();
    assert_eq!(conn(&design, &top, "u0", "i"), [s("a", 7, 4)]);
    assert_eq!(
        conn(&design, &top, "u1", "i"),
        [s("a", 3, 0)],
        "back-referenced body is connected too"
    );
    assert_eq!(conn(&design, &top, "u1", "o"), [s("m", 3, 0)]);
    assert_eq!(top.instances[0].child, top.instances[1].child);
    // trace a[5] -> u0.i[1] and -> y[5] through the leaf assign and top assign
    let hier = design.resolve("top").unwrap().hier;
    let t = design
        .trace(&hier, net_id(&top, "a"), Some((5, 5)))
        .unwrap();
    assert!(
        t.loads
            .iter()
            .any(|l| matches!(l.kind, EndpointKind::InstancePin { .. })
                && l.lsb == 1
                && l.msb == 1)
    );
    assert!(
        t.loads
            .iter()
            .any(|l| matches!(l.kind, EndpointKind::RootPort(_)) && l.lsb == 5),
        "{:#?}",
        t.loads
    );
}

#[test]
fn hand_written_ast_error_paths() {
    let ast = mini();
    // unwritable output directory: a regular file in the way
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("file");
    std::fs::write(&f, "x").unwrap();
    assert!(matches!(
        build_design_from_ast(&ast, &f.join("sub")),
        Err(FrontendError::Io(_))
    ));
    // empty AST: nothing to build, but not a panic
    let empty: AstJson =
        serde_json::from_str(r#"{"design":{"name":"$root","kind":"Root"}}"#).unwrap();
    let out = build_design_from_ast(&empty, dir.path()).unwrap();
    assert!(out.modules.is_empty());
    // invalid JSON shape
    assert!(serde_json::from_str::<AstJson>("{").is_err());
}

#[test]
fn unreadable_source_is_warned_not_fatal() {
    let ast = mini();
    let d = discover_ast(&ast);
    let (_db, rep) = build_module_with_report(&ast, &d.modules[0]).unwrap();
    assert!(
        rep.items
            .iter()
            .any(|i| i.kind == ReportKind::Warning && i.detail.contains("unreadable"))
    );
}

// ------------------------------------------------------------------ T2d: schema v3 adoption

fn flag_kinds(db: &ModuleDb, inst: &str) -> Vec<(ConnFlagKind, String)> {
    db.flags_of(inst_id(db, inst))
        .map(|f| (f.kind, db.string(f.child_port).to_string()))
        .collect()
}

#[test]
fn flags_visible_via_flags_of() {
    if !have_slang() {
        return;
    }
    let b = build_sv(KINDS, "t");
    let db = b.root_db();
    assert_eq!(
        flag_kinds(&db, "u_dyn"),
        [(ConnFlagKind::DynamicIndex, "x".to_string())]
    );
    assert_eq!(
        flag_kinds(&db, "u_cplx"),
        [(ConnFlagKind::ComplexExpr, "x".to_string())]
    );
    assert_eq!(
        flag_kinds(&db, "u_mid"),
        [(ConnFlagKind::ComplexExpr, "x".to_string())]
    );
    let f = db.flags_of(inst_id(&db, "u_cplx")).next().unwrap();
    assert!(db.string(f.text).contains("BinaryOp"));
    // the derived report view agrees with the DB
    let rep = &b
        .out
        .modules
        .iter()
        .find(|m| m.report.module == "t")
        .unwrap()
        .report;
    assert_eq!(
        rep.count(ReportKind::ComplexExpr) + rep.count(ReportKind::DynamicIndex),
        db.connection_flags.len()
    );

    let b = build_fixture(&["interfaces_modports/ifc.sv"], "im_top");
    let top = b.root_db();
    let n = top
        .instances
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            top.flags_of(InstId(*i as u32))
                .any(|f| f.kind == ConnFlagKind::InterfaceConnection)
        })
        .count();
    assert_eq!(n, 5);
    assert_eq!(
        top.connection_flags.len(),
        b.out
            .modules
            .iter()
            .find(|m| m.report.module == "im_top")
            .unwrap()
            .report
            .count(ReportKind::InterfaceConnection)
    );
}

#[test]
fn ghost_instance_connections_and_trace() {
    if !have_slang() {
        return;
    }
    let b = build_fixture(&["missing_child/top.sv"], "mc_top");
    let top = b.root_db();
    let ghost = inst_id(&top, "u_ghost");
    let mut u: Vec<_> = top
        .unresolved_conns
        .iter()
        .filter(|c| c.inst == ghost)
        .map(|c| (top.string(c.port_name).to_string(), c.dir_hint))
        .collect();
    u.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        u,
        [
            ("in".to_string(), Some(PortDir::Input)),
            ("out".to_string(), Some(PortDir::Output))
        ]
    );
    let hier = b.design.resolve("mc_top").unwrap().hier;
    // a -> ghost.in
    let t = b
        .design
        .trace(&hier, net_id(&top, "a"), Some((0, 0)))
        .unwrap();
    assert!(
        t.unresolved.iter().any(|e| matches!(&e.kind,
            EndpointKind::Unresolved { inst, port_name } if *inst == ghost && port_name == "in")),
        "{:#?}",
        t.unresolved
    );
    // w <- ghost.out
    let t = b
        .design
        .trace(&hier, net_id(&top, "w"), Some((0, 0)))
        .unwrap();
    assert!(
        t.unresolved.iter().any(|e| matches!(&e.kind,
            EndpointKind::Unresolved { inst, port_name } if *inst == ghost && port_name == "out")),
        "{:#?}",
        t.unresolved
    );
}

#[test]
fn resolve_generate_instances_end_to_end() {
    if !have_slang() {
        return;
    }
    // hier.sv: top.u_mid.g[1].u
    let b = build_fixture(&["hier.sv"], "top");
    let r = b.design.resolve("top.u_mid.g[1].u").unwrap();
    assert_eq!(r.hier.insts.len(), 2);
    assert!(matches!(r.target, Target::Module(_)));
    let legacy = b.design.resolve("top.u_mid.g[1].u").unwrap();
    assert_eq!(r, legacy);
    let r2 = b.design.resolve("top.u_mid.g[2].u").unwrap();
    assert_ne!(r.hier.insts, r2.hier.insts);

    // params_generates: nested generate blocks inside nested modules
    let b = build_fixture(&["params_generates/gen.sv"], "pg_top");
    let r = b
        .design
        .resolve("pg_top.u_grid.row[0].first.u_row")
        .unwrap();
    assert_eq!(r.hier.insts.len(), 2);
    let r = b
        .design
        .resolve("pg_top.u_grid.row[1].rest.rep[0].u_row.col[1].u_cell")
        .unwrap();
    assert_eq!(r.hier.insts.len(), 3);
    assert!(matches!(r.target, Target::Module(_)));
    assert!(
        b.design
            .resolve("pg_top.u_grid.row[5].first.u_row")
            .is_err()
    );
}
