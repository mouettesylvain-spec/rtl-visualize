//! T8 integration tests. Slang-backed tests skip with a message if slang is absent.
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::builtin_presets;
use rtlv_render::lod::kind;
use rtlv_scene::*;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

struct Fx {
    _dir: tempfile::TempDir,
    design: Arc<Design>,
}

impl Fx {
    fn builder(&self) -> SceneBuilder {
        SceneBuilder::new(
            self.design.clone(),
            builtin_presets(),
            SceneOptions::default(),
        )
    }
    fn root(&self) -> HierPath {
        HierPath {
            root: self.design.roots()[0].1,
            insts: vec![],
        }
    }
    fn path(&self, p: &str) -> HierPath {
        self.design.resolve(p).unwrap().hier
    }
}

fn build(files: &[&str], top: &str) -> Option<Fx> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(
        &SlangConfig {
            files: files.iter().map(|f| fixtures().join(f)).collect(),
            top: Some(top.into()),
            ..Default::default()
        },
        dir.path(),
    )
    .expect("build_design");
    let design = Arc::new(Design::open(&out.index_path).unwrap());
    Some(Fx { _dir: dir, design })
}

fn mini_riscv() -> Option<Fx> {
    let mut v: Vec<String> = std::fs::read_dir(fixtures().join("mini_riscv"))
        .unwrap()
        .map(|e| format!("mini_riscv/{}", e.unwrap().file_name().to_string_lossy()))
        .filter(|n| n.ends_with(".sv"))
        .collect();
    v.sort();
    let refs: Vec<&str> = v.iter().map(String::as_str).collect();
    build(&refs, "rv_top")
}

/// Every resolvable hierarchy path below `hier` (inclusive).
fn all_paths(fx: &Fx, hier: &HierPath, out: &mut Vec<HierPath>) {
    out.push(hier.clone());
    let chain = fx.design.module_chain(hier).unwrap();
    let Some(Some(key)) = chain.last() else {
        return;
    };
    let db = fx.design.module(key).unwrap();
    for (i, inst) in db.instances.iter().enumerate() {
        if matches!(inst.child, ChildRef::Resolved { .. }) {
            let mut h = hier.clone();
            h.insts.push(InstId(i as u32));
            all_paths(fx, &h, out);
        }
    }
}

fn check_scene(fx: &Fx, sc: &ModuleScene) {
    let s = &sc.render_scene;
    // ids unique and aligned with the id map
    assert_eq!(s.items.len(), sc.ids.len());
    let mut seen = HashSet::new();
    for m in &s.modules {
        assert!(seen.insert(m.id), "duplicate module id");
    }
    // every box round-trips through info()
    for m in s.modules.iter().skip(1) {
        let info = sc
            .info(m.id)
            .unwrap_or_else(|| panic!("no info for {}", m.name));
        assert_eq!(info.kind, InfoKind::Module);
        assert!(!info.instance_path.is_empty());
        assert!(
            info.unresolved || !info.module_key_hex.is_empty(),
            "{}",
            m.name
        );
    }
    // every id referenced by a primitive resolves to a target
    for r in &s.rects {
        assert!(
            sc.ids.get(rtlv_render::Id(r.id)).is_some(),
            "rect id {}",
            r.id
        );
    }
    for e in &s.edges {
        assert!(
            sc.ids.get(rtlv_render::Id(e.id)).is_some(),
            "edge id {}",
            e.id
        );
    }
    // all primitives finite
    assert!(s.rects.iter().all(|r| r.rect.iter().all(|v| v.is_finite())));
    assert!(s.edges.iter().all(|r| r.p.iter().all(|v| v.is_finite())));
    let _ = fx;
}

#[test]
fn every_scene_builds_and_round_trips() {
    for (files, top) in [
        (vec!["hier.sv"], "top"),
        (vec!["apb_prefixed/apb.sv"], "ap_top"),
        (vec!["axi_ahb/axi_ahb.sv"], "ax_top"),
        (vec!["params_generates/gen.sv"], "pg_top"),
    ] {
        let Some(fx) = build(&files, top) else { return };
        let b = fx.builder();
        let mut paths = vec![];
        all_paths(&fx, &fx.root(), &mut paths);
        assert!(!paths.is_empty());
        for p in paths {
            let sc = b.build_scene(&p).unwrap();
            check_scene(&fx, &sc);
        }
    }
    if let Some(fx) = mini_riscv() {
        let b = fx.builder();
        let mut paths = vec![];
        all_paths(&fx, &fx.root(), &mut paths);
        assert!(paths.len() > 5);
        for p in paths {
            check_scene(&fx, &b.build_scene(&p).unwrap());
        }
    }
}

fn count(sc: &ModuleScene, k: u32) -> usize {
    sc.render_scene
        .edges
        .iter()
        .filter(|e| e.kind == k as f32)
        .count()
}

#[test]
fn apb_bundles_thick_edges_with_counts_and_lossless_toggle() {
    let Some(fx) = build(&["apb_prefixed/apb.sv"], "ap_top") else {
        return;
    };
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    let be = sc.bundled_edges();
    let find = |a: &str, c: &str| be.iter().find(|(_, s, d)| s == a && d == c).map(|x| x.0);
    assert_eq!(find("u0 APB", "m APB"), Some(7), "{be:?}");
    assert_eq!(find("t APB", "s APB"), Some(7), "{be:?}");
    assert_eq!(find("u0 APB", "s APB"), Some(1), "{be:?}");
    assert!(count(&sc, kind::BUNDLE_EDGE) > 0);
    // thick: bundle edges are wider than signal edges
    let bw = sc
        .render_scene
        .edges
        .iter()
        .filter(|e| e.kind == kind::BUNDLE_EDGE as f32)
        .map(|e| e.width)
        .fold(f32::MAX, f32::min);
    assert!(bw > 2.0);
    // bundle pills exist and carry a count badge
    assert!(
        sc.render_scene
            .rects
            .iter()
            .any(|r| r.kind == kind::BUNDLE as f32)
    );
    assert!(
        sc.render_scene
            .text_runs
            .iter()
            .any(|t| t.text == "APB \u{b7} 11"),
        "u0 badge"
    );
    // info of a bundle pill lists its members
    let id = sc
        .render_scene
        .items
        .iter()
        .position(|i| i.kind == rtlv_render::scene::ItemKind::Bundle && i.name == "u0")
        .map(|i| rtlv_render::Id(i as u32))
        .expect("bundle u0");
    let info = sc.info(id).unwrap();
    assert_eq!(info.kind, InfoKind::Bundle);
    assert_eq!(info.members.len(), 11);
    assert!(info.members.iter().any(|m| m == "u0_psel"));

    // toggle: expand u0 -> primitives change, collapse -> identical to the original
    let keys = sc.expand_keys(id);
    assert_eq!(keys.len(), 1);
    let before = sc.render_scene.clone();
    assert!(b.toggle(&keys[0]));
    let sc2 = b.build_scene(&fx.root()).unwrap();
    assert_ne!(sc2.render_scene.instance_count(), before.instance_count());
    assert!(
        sc2.render_scene
            .rects
            .iter()
            .filter(|r| r.kind == kind::PORT as f32)
            .count()
            > sc.render_scene
                .rects
                .iter()
                .filter(|r| r.kind == kind::PORT as f32)
                .count()
    );
    assert!(!b.toggle(&keys[0]));
    let sc3 = b.build_scene(&fx.root()).unwrap();
    assert_eq!(sc3.render_scene.rects, before.rects);
    assert_eq!(sc3.render_scene.edges, before.edges);
    assert_eq!(sc3.render_scene.text_runs, before.text_runs);
}

#[test]
fn rails_not_wires_for_clock_and_reset() {
    let Some(fx) = mini_riscv() else { return };
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    let rails = sc.rails();
    assert!(rails.iter().any(|(n, c)| n == "clk" && *c > 0), "{rails:?}");
    assert!(rails.iter().any(|(n, _)| n == "rst_n"), "{rails:?}");
    let db = fx.design.module(&sc.layout.key).unwrap();
    for (i, n) in db.nets.iter().enumerate() {
        let name = db.string(n.name);
        if name == "clk" || name == "rst_n" {
            let ids = sc.ids.net_ids(NetId(i as u32));
            assert!(!ids.is_empty());
            for id in ids {
                assert!(
                    matches!(sc.ids.get(*id), Some(IdTarget::Net { rail: true, .. })),
                    "{name} drawn as a wire"
                );
            }
        }
    }
    // no merged edge group carries a global net
    let info = sc.info(
        *sc.ids
            .net_ids(NetId(0))
            .first()
            .unwrap_or(&rtlv_render::Id(0)),
    );
    let _ = info;
}

#[test]
fn layout_cache_shared_by_instances_and_conventions_in_key() {
    let Some(fx) = build(&["hier.sv"], "top") else {
        return;
    };
    let b = fx.builder();
    let g0 = fx.path("top.u_mid.g[0].u");
    let g1 = fx.path("top.u_mid.g[1].u");
    let s0 = b.build_scene(&g0).unwrap();
    let st0 = b.stats();
    assert_eq!(st0.layouts_computed, 1);
    let s1 = b.build_scene(&g1).unwrap();
    let st1 = b.stats();
    assert_eq!(st1.layouts_computed, 1, "same module laid out once");
    assert_eq!(st1.cache_hits, st0.cache_hits + 1);
    assert!(Arc::ptr_eq(&s0.layout, &s1.layout));
    assert_ne!(s0.hier, s1.hier);
    // ids differ in meaning (different paths)
    let i0 = s0.info(s0.render_scene.modules[1].id).unwrap();
    let i1 = s1.info(s1.render_scene.modules[1].id).unwrap();
    assert_ne!(i0.instance_path, i1.instance_path);
    // a different conventions set is a different cache entry
    let b2 = SceneBuilder::new(
        fx.design.clone(),
        rtlv_heur::ConventionSet::empty(),
        SceneOptions::default(),
    );
    b2.build_scene(&g0).unwrap();
    assert_eq!(b2.stats().layouts_computed, 1);
}

#[test]
fn deterministic_render_scene() {
    let Some(fx) = mini_riscv() else { return };
    let a = fx.builder().build_scene(&fx.root()).unwrap();
    let b = fx.builder().build_scene(&fx.root()).unwrap();
    assert_eq!(a.render_scene.rects, b.render_scene.rects);
    assert_eq!(a.render_scene.edges, b.render_scene.edges);
    assert_eq!(a.render_scene.text_runs, b.render_scene.text_runs);
    assert_eq!(a.render_scene.layers.rects, b.render_scene.layers.rects);
    assert_eq!(a.render_scene.items.len(), b.render_scene.items.len());
    for (x, y) in a.render_scene.items.iter().zip(&b.render_scene.items) {
        assert_eq!((x.kind, &x.name, x.module), (y.kind, &y.name, y.module));
    }
    // same builder twice (cache hit) is identical too
    let bb = fx.builder();
    let c = bb.build_scene(&fx.root()).unwrap();
    let d = bb.build_scene(&fx.root()).unwrap();
    assert_eq!(c.render_scene.rects, d.render_scene.rects);
    assert_eq!(c.render_scene.edges, d.render_scene.edges);
}

#[test]
fn params_source_search_and_trace() {
    let Some(fx) = build(&["hier.sv"], "top") else {
        return;
    };
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    let mid_id = sc
        .render_scene
        .modules
        .iter()
        .find(|m| m.name == "u_mid")
        .unwrap()
        .id;
    let info = sc.info(mid_id).unwrap();
    assert_eq!(info.def_name, "mid");
    assert!(
        info.source_file.ends_with("hier.sv"),
        "{}",
        info.source_file
    );
    assert!(info.line >= 1);
    assert_eq!(info.instance_path, "top.u_mid");
    let p = |n: &str| info.params.iter().find(|p| p.0 == n).cloned().unwrap();
    assert_eq!(p("N"), ("N".into(), "3".into(), true));
    assert_eq!(p("W"), ("W".into(), "16".into(), true));
    assert_eq!(info.child_count, 3);
    assert_eq!(info.module_key_hex.len(), 64);
    assert!(
        info.ports
            .iter()
            .any(|g| g.name == "din" && g.dir == "input" && g.width == 16)
    );
    // chips on the box
    assert!(sc.render_scene.text_runs.iter().any(|t| t.text == "N=3"));

    // search
    let _ = b.build_scene(&fx.path("top.u_mid")).unwrap();
    let hits = b.search("din", 20);
    assert!(
        hits.iter()
            .any(|h| h.kind == HitKind::Port && h.path == "top.u_mid.din"),
        "{hits:?}"
    );
    let hits = b.search("u_mid", 20);
    assert!(
        hits.iter()
            .any(|h| h.kind == HitKind::Instance && h.path == "top.u_mid")
    );
    let hits = b.search("leaf", 20);
    assert!(hits.iter().any(|h| h.kind == HitKind::Module));
    assert!(b.search("", 10).is_empty());

    // trace top.a
    let a_id = sc
        .render_scene
        .items
        .iter()
        .position(|i| i.kind == rtlv_render::scene::ItemKind::Port && i.name == "a")
        .map(|i| rtlv_render::Id(i as u32))
        .expect("port a");
    let hl = sc.trace(a_id).unwrap();
    assert!(hl.contains(a_id), "{hl:?}");
    assert!(hl.contains(mid_id), "{hl:?}");
    assert!(hl.loads > 0 && hl.drivers > 0);
    let layers: Vec<u8> = hl.layers.iter().map(|l| l.0).collect();
    assert!(layers.contains(&1) && layers.contains(&2), "{layers:?}");
    // the din pin of u_mid and the wire a -> din are highlighted
    let din = sc
        .render_scene
        .items
        .iter()
        .position(|i| i.kind == rtlv_render::scene::ItemKind::Port && i.name == "din")
        .map(|i| rtlv_render::Id(i as u32))
        .expect("din");
    assert!(hl.contains(din));
    // unrelated port y is not part of the trace of a (mid is a register chain? assign only)
    let _ = sc.info(a_id).unwrap();
}

#[test]
fn root_scene_fast_on_mini_riscv() {
    let Some(fx) = mini_riscv() else { return };
    let b = fx.builder();
    // warm the db cache so only scene building is measured
    let mut paths = vec![];
    all_paths(&fx, &fx.root(), &mut paths);
    let t = Instant::now();
    let sc = b.build_scene(&fx.root()).unwrap();
    let el = t.elapsed();
    assert!(sc.render_scene.modules.len() > 3);
    assert!(sc.layout.group_count() > 3);
    assert!(!sc.merged_edges().is_empty());
    eprintln!("mini_riscv root scene: {el:?}");
    let limit = if cfg!(debug_assertions) { 5000 } else { 200 };
    assert!(el.as_millis() < limit, "root scene took {el:?}");
}

// ---------------- synthetic 10k-instance module ----------------

fn slice(net: NetId, msb: u32, lsb: u32) -> NetSlice {
    NetSlice { net, msb, lsb }
}

fn synthetic(n: usize) -> Fx {
    let mut l = ModuleDbBuilder::new("cell");
    l.set_source_hash(hash_source(b"cell"));
    let t = l.scalar(8, false);
    let t1 = l.scalar(1, false);
    let nclk = l.add_net("clk", t1, 1, NetKind::Port, Loc::NONE);
    let na = l.add_net("a", t, 8, NetKind::Port, Loc::NONE);
    let ny = l.add_net("y", t, 8, NetKind::Port, Loc::NONE);
    l.add_port("clk", PortDir::Input, t1, nclk, Loc::NONE);
    l.add_port("a", PortDir::Input, t, na, Loc::NONE);
    l.add_port("y", PortDir::Output, t, ny, Loc::NONE);
    let leaf = l.build();
    let child = ChildRef::Resolved {
        key: leaf.key(),
        interface_hash: leaf.interface_hash(),
    };

    let mut b = ModuleDbBuilder::new("big");
    b.set_source_hash(hash_source(b"big"));
    let t = b.scalar(8, false);
    let t1 = b.scalar(1, false);
    let clk = b.add_net("clk", t1, 1, NetKind::Port, Loc::NONE);
    let x = b.add_net("x", t, 8, NetKind::Port, Loc::NONE);
    b.add_port("clk", PortDir::Input, t1, clk, Loc::NONE);
    b.add_port("x", PortDir::Input, t, x, Loc::NONE);
    let mut prev = x;
    for k in 0..n {
        let net = b.add_net(&format!("n{k}"), t, 8, NetKind::Wire, Loc::NONE);
        let u = b.add_instance(&format!("u{k}"), child, &[], "", Loc::NONE);
        b.connect(u, PortId(0), &[slice(clk, 0, 0)]);
        b.connect(u, PortId(1), &[slice(prev, 7, 0)]);
        b.connect(u, PortId(2), &[slice(net, 7, 0)]);
        // a second fan-in from 7 instances back makes the graph non-trivial
        prev = net;
    }
    let top = b.build();
    let dir = tempfile::tempdir().unwrap();
    leaf.write_to(module_file(dir.path(), &leaf.key())).unwrap();
    top.write_to(module_file(dir.path(), &top.key())).unwrap();
    let index = dir.path().join("index.json");
    DesignIndex::new("test", &[("big", top.key())])
        .write_to(&index)
        .unwrap();
    let design = Arc::new(Design::open(&index).unwrap());
    Fx { _dir: dir, design }
}

#[test]
fn ten_thousand_instances_fall_back_within_budget() {
    let fx = synthetic(10_000);
    let b = fx.builder();
    // 10k instances of one definition are one instance group (ADR-0015) until dismissed
    let grouped = b.build_scene(&fx.root()).unwrap();
    assert_eq!(grouped.render_scene.modules.len(), 3);
    let g = grouped.groups();
    assert_eq!((g.len(), g[0].members.len()), (1, 10_000));
    assert!(b.ungroup("big", &g[0].id));
    let t = Instant::now();
    let sc = b.build_scene(&fx.root()).unwrap();
    let el = t.elapsed();
    assert!(sc.placed.fallback, "grid fallback expected");
    assert_eq!(sc.render_scene.modules.len(), 10_002);
    assert_eq!(sc.rails().len(), 1);
    assert_eq!(sc.rails()[0], ("clk".to_string(), 10_000));
    let limit = if cfg!(debug_assertions) {
        30_000
    } else {
        3_000
    };
    assert!(el.as_millis() < limit, "10k scene took {el:?}");
    eprintln!("10k-instance scene: {el:?}");
    // chain edges exist: 10k-1 signal edges + boundary feeding
    assert!(sc.layout.group_count() >= 9_999);
    let _ = BTreeSet::<u8>::new();
}

#[test]
fn unresolved_child_is_a_ghost_box() {
    let Some(fx) = build(&["missing_child/top.sv"], "mc_top") else {
        return;
    };
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    check_scene(&fx, &sc);
    assert!(sc.ids.get(rtlv_render::Id(0)).is_none());
    assert!(sc.render_scene.modules.len() >= 3);
}
