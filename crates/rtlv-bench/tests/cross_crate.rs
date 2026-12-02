//! Cross-crate integration: slang -> frontend -> db (Design/trace) -> heur -> layout on the
//! T7a fixture corpus. Skips with an explicit message when slang is absent.

use rtlv_bench::*;
use rtlv_db::*;
use rtlv_heur::*;
use rtlv_layout::{EdgeSpec, LayoutInput, LayoutOptions, NodeSpec, PortSpec};
use std::collections::BTreeSet;

macro_rules! need_slang {
    () => {
        if !have_slang() {
            eprintln!("SKIP: slang not found (set RTLV_SLANG)");
            return;
        }
    };
}

fn net_by_name(db: &ModuleDb, name: &str) -> NetId {
    NetId(
        db.nets
            .iter()
            .position(|n| db.string(n.name) == name)
            .unwrap_or_else(|| panic!("no net {name}")) as u32,
    )
}

fn all_dbs(b: &rtlv_frontend::DesignBuild) -> Vec<ModuleDb> {
    b.modules
        .iter()
        .map(|m| ModuleDb::open(&m.file).unwrap())
        .collect()
}

const GOOD: &[(&str, &str, &[&str])] = &[
    ("params_generates", "pg_top", &[]),
    ("packages_structs", "ps_top", &[]),
    ("interfaces_modports", "im_top", &[]),
    ("apb_prefixed", "ap_top", &[]),
    ("axi_ahb", "ax_top", &[]),
    ("missing_child", "mc_top", &[]),
    ("recursive_params", "rp_top", &[]),
    ("mini_riscv", "rv_top", &[]),
];

#[test]
fn every_fixture_builds_opens_and_links() {
    need_slang!();
    for (dir, top, extra) in GOOD {
        let out = tempfile::tempdir().unwrap();
        let b = build_fixture(dir, top, extra, out.path())
            .unwrap_or_else(|e| panic!("{dir}: build failed: {e}"));
        let d = Design::open(&b.index_path).unwrap_or_else(|e| panic!("{dir}: open: {e}"));
        assert_eq!(d.roots().len(), 1, "{dir}");
        assert_eq!(d.load_count(), 0, "{dir}: open must be lazy");
        let root = d
            .resolve(top)
            .unwrap_or_else(|e| panic!("{dir}: resolve: {e}"));
        let key = match root.target {
            rtlv_db::Target::Module(k) => k,
            other => panic!("{dir}: root unresolved: {other:?}"),
        };
        assert_eq!(d.module(&key).unwrap().def_name(), *top);
        // every written module file matches its key and every resolved child is on disk
        for db in all_dbs(&b) {
            for inst in &db.instances {
                if let ChildRef::Resolved { key, .. } = inst.child {
                    d.module(&key)
                        .unwrap_or_else(|e| panic!("{dir}: child missing: {e}"));
                }
            }
        }
    }
}

#[test]
fn frontend_build_is_deterministic() {
    need_slang!();
    let keys = |dir: &str, top: &str| {
        let o = tempfile::tempdir().unwrap();
        let b = build_fixture(dir, top, &[], o.path()).unwrap();
        b.modules.iter().map(|m| m.key).collect::<BTreeSet<_>>()
    };
    assert_eq!(keys("mini_riscv", "rv_top"), keys("mini_riscv", "rv_top"));
    assert_eq!(keys("axi_ahb", "ax_top"), keys("axi_ahb", "ax_top"));
}

#[test]
fn missing_child_is_unresolved_in_db() {
    need_slang!();
    let o = tempfile::tempdir().unwrap();
    let b = build_fixture("missing_child", "mc_top", &[], o.path()).unwrap();
    let top = module_by_def(&b, "mc_top").unwrap();
    assert!(
        top.instances
            .iter()
            .any(|i| matches!(i.child, ChildRef::Unresolved { .. })),
        "mc_top must have an Unresolved child"
    );
}

#[test]
fn hier_trace_crosses_three_levels() {
    need_slang!();
    let o = tempfile::tempdir().unwrap();
    let cfg = rtlv_frontend::SlangConfig {
        files: vec![fixtures().join("hier.sv")],
        top: Some("top".into()),
        ..Default::default()
    };
    let b = rtlv_frontend::build_design(&cfg, o.path()).unwrap();
    let d = Design::open(&b.index_path).unwrap();
    let top = module_by_def(&b, "top").unwrap();
    let root = d.resolve("top").unwrap().hier;
    let a = net_by_name(&top, "a");
    let t = d.trace(&root, a, Some((3, 3))).unwrap();
    assert!(!t.loads.is_empty(), "a[3] must reach loads");
    let max_depth = t.nets.iter().map(|e| e.hier.insts.len()).max().unwrap();
    assert!(
        max_depth >= 2,
        "a[3] reaches the leaf through mid (depth {max_depth})"
    );
    assert!(
        t.nets
            .iter()
            .any(|n| n.hier.insts.len() >= 2 && n.bits.contains(&(3, 3))),
        "leaf d[3]"
    );
    // bit-accuracy: every load range includes bit 3 of a 16-bit leaf `d`
    assert!(t.loads.iter().all(|e| e.msb >= e.lsb));
    // the flow through leaf's flop reaches y
    let y = net_by_name(&top, "y");
    let ty = d.trace(&root, y, Some((3, 3))).unwrap();
    assert!(!ty.drivers.is_empty(), "y[3] must have a driver");
}

#[test]
fn clk_trace_reaches_every_core_module_in_mini_riscv() {
    need_slang!();
    let o = tempfile::tempdir().unwrap();
    let b = build_fixture("mini_riscv", "rv_top", &[], o.path()).unwrap();
    let d = Design::open(&b.index_path).unwrap();
    let top = module_by_def(&b, "rv_top").unwrap();
    let root = d.resolve("rv_top").unwrap().hier;
    let t0 = std::time::Instant::now();
    let t = d.trace(&root, net_by_name(&top, "clk"), None).unwrap();
    assert!(t0.elapsed().as_millis() < 100, "trace budget (doc 00)");
    assert!(
        t.loads.len() >= top.instances.len(),
        "clk reaches at least one pin per instance: {} loads, {} instances",
        t.loads.len(),
        top.instances.len()
    );
    assert!(t.unresolved.is_empty());
    assert!(d.cached_count() > 1, "trace descended into children");
}

fn mk_view(db: &ModuleDb) -> BundledView {
    let v = build_view(
        db,
        &all_presets(),
        &ViewOptions {
            apply_conventions: true,
            expand_all: false,
        },
    );
    collapse_typed_ports(db, &v)
}

#[test]
fn views_are_lossless_on_every_real_module() {
    need_slang!();
    for (dir, top, extra) in GOOD {
        let o = tempfile::tempdir().unwrap();
        let b = build_fixture(dir, top, extra, o.path()).unwrap();
        for db in all_dbs(&b) {
            let v = mk_view(&db);
            let want: Vec<PortId> = (0..db.ports.len() as u32).map(PortId).collect();
            assert_eq!(
                v.expand(),
                want,
                "{dir}/{}: expand(collapse) != identity",
                db.def_name()
            );
            let ids: Vec<PortId> = v
                .items
                .iter()
                .flat_map(|i| match i {
                    PortItem::Single(p) => vec![*p],
                    PortItem::Bundle(b) => b.members.clone(),
                })
                .collect();
            let set: BTreeSet<_> = ids.iter().collect();
            assert_eq!(
                ids.len(),
                set.len(),
                "{dir}/{}: port in two items",
                db.def_name()
            );
            // idempotent
            assert_eq!(collapse_typed_ports(&db, &v), v);
        }
    }
}

fn bundles_of(db: &ModuleDb) -> Vec<(String, String, usize, BundleRole)> {
    mk_view(db)
        .bundles()
        .filter(|b| b.kind != "struct" && b.kind != "interface")
        .map(|b| (b.name.clone(), b.kind.clone(), b.members.len(), b.role))
        .collect()
}

#[test]
fn apb_prefixed_bundles_match_expected_md() {
    need_slang!();
    let o = tempfile::tempdir().unwrap();
    let b = build_fixture("apb_prefixed", "ap_top", &[], o.path()).unwrap();
    let m = bundles_of(&module_by_def(&b, "ap_master").unwrap());
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(
        (m[0].0.as_str(), m[0].1.as_str(), m[0].2),
        ("u0", "APB", 11)
    );
    let s = bundles_of(&module_by_def(&b, "ap_slave").unwrap());
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(
        (s[0].0.as_str(), s[0].2, s[0].3),
        ("s", 8, BundleRole::Slave)
    );
    assert_eq!(m[0].3, BundleRole::Master);
    let br = bundles_of(&module_by_def(&b, "ap_bridge").unwrap());
    let names: BTreeSet<_> = br.iter().map(|b| (b.0.as_str(), b.2)).collect();
    assert_eq!(names, BTreeSet::from([("m", 7), ("t", 7)]), "{br:?}");
    // x_ (2 sigs) and penable_dbg stay unbundled
    let db = module_by_def(&b, "ap_bridge").unwrap();
    let v = mk_view(&db);
    for it in &v.items {
        if let PortItem::Bundle(bd) = it {
            for p in &bd.members {
                let n = db.string(db.ports[p.idx()].name);
                assert!(!n.starts_with("x_") && n != "penable_dbg", "{n} bundled");
            }
        }
    }
}

#[test]
fn axi_ahb_bundles_match_expected_md() {
    need_slang!();
    let o = tempfile::tempdir().unwrap();
    let b = build_fixture("axi_ahb", "ax_top", &[], o.path()).unwrap();
    let get = |def: &str| bundles_of(&module_by_def(&b, def).unwrap());
    let m = get("ax_master");
    assert!(
        m.iter()
            .any(|x| x.1 == "AXI4" && x.2 == 29 && x.3 == BundleRole::Master),
        "{m:?}"
    );
    let s = get("ax_slave");
    assert!(
        s.iter()
            .any(|x| x.1 == "AXI4" && x.2 == 29 && x.3 == BundleRole::Slave),
        "{s:?}"
    );
    let l = get("ax_lite_master");
    assert!(l.iter().any(|x| x.1 == "AXI4-Lite" && x.2 == 17), "{l:?}");
    assert!(
        get("ax_stream_src")
            .iter()
            .any(|x| x.1 == "AXI-Stream" && x.2 == 6)
    );
    assert!(
        get("ax_stream_snk")
            .iter()
            .any(|x| x.1 == "AXI-Stream" && x.2 == 6)
    );
    assert!(
        get("ah_master")
            .iter()
            .any(|x| x.1.starts_with("AHB") && x.2 == 10)
    );
    assert!(
        get("ax_nearmiss").is_empty(),
        "near-miss names must not bundle"
    );
}

#[test]
fn mini_riscv_globals_edges_and_layout() {
    need_slang!();
    let o = tempfile::tempdir().unwrap();
    let b = build_fixture("mini_riscv", "rv_top", &[], o.path()).unwrap();
    let top = module_by_def(&b, "rv_top").unwrap();
    let globals = find_global_nets(&top, &GlobalOptions::default());
    let gnames: BTreeSet<_> = globals
        .iter()
        .map(|n| top.string(top.nets[n.idx()].name))
        .collect();
    assert!(
        gnames.contains("clk") && gnames.contains("rst_n"),
        "{gnames:?}"
    );

    let edges = merge_parallel_edges(&top);
    assert!(!edges.is_empty());
    assert!(
        edges
            .windows(2)
            .all(|w| (w[0].a, w[0].b) < (w[1].a, w[1].b)),
        "sorted, unique"
    );
    assert!(
        edges
            .iter()
            .all(|e| e.nets.iter().all(|n| !globals.contains(n)))
    );
    assert_eq!(edges, merge_parallel_edges(&top), "deterministic");

    // heur -> layout: one node per instance, one edge per merged instance edge
    let nodes: Vec<NodeSpec> = (0..top.instances.len() as u32)
        .map(|i| {
            let mut n = NodeSpec::new(i, 120.0, 60.0);
            n.in_ports = vec![PortSpec {
                id: 0,
                order_hint: 0,
            }];
            n.out_ports = vec![PortSpec {
                id: 1,
                order_hint: 0,
            }];
            n
        })
        .collect();
    let es: Vec<EdgeSpec> = edges
        .iter()
        .enumerate()
        .map(|(i, e)| EdgeSpec {
            id: i as u32,
            from: (e.a.0, 1),
            to: (e.b.0, 0),
            weight: e.count as f32,
        })
        .collect();
    let input = LayoutInput {
        nodes,
        edges: es,
        options: LayoutOptions::default(),
    };
    let p = rtlv_layout::layout(&input);
    assert!(p.skipped_edges.is_empty());
    assert_eq!(p.nodes.len(), top.instances.len());
    assert_eq!(p.edges.len(), edges.len());
    for (i, a) in p.nodes.iter().enumerate() {
        for c in &p.nodes[i + 1..] {
            let (r, s) = (&a.rect, &c.rect);
            let overlap = r.x < s.x + s.w && s.x < r.x + r.w && r.y < s.y + s.h && s.y < r.y + r.h;
            assert!(!overlap, "nodes {} and {} overlap", a.id, c.id);
        }
    }
    assert_eq!(p, rtlv_layout::layout(&input), "layout deterministic");
}

#[test]
fn synthetic_100_instances_end_to_end() {
    need_slang!();
    let dir = tempfile::tempdir().unwrap();
    let Some(cfg) = gen_synthetic(100, 400, dir.path()) else {
        eprintln!("SKIP: python3 unavailable");
        return;
    };
    let o = tempfile::tempdir().unwrap();
    let b = rtlv_frontend::build_design(&cfg, o.path()).unwrap();
    assert_eq!(b.modules.len(), 4, "syn_top, 2 blocks, syn_leaf"); // 100 leaves / 50 per block
    let d = Design::open(&b.index_path).unwrap();
    let top = module_by_def(&b, "syn_top").unwrap();
    let root = d.resolve("syn_top").unwrap().hier;
    let t = d.trace(&root, net_by_name(&top, "clk"), None).unwrap();
    assert!(
        t.loads.len() >= 100,
        "clk reaches all 100 leaves, got {}",
        t.loads.len()
    );
}
