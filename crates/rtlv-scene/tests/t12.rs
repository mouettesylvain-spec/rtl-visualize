//! T12 (ADR-0008): dense merge, user arrangement, selection -> ports, parameter summaries, and
//! snapshots (`RTLV_SNAP_DIR=<dir>`; Ibex / CVA6 when `RTLV_IBEX_INDEX` / `RTLV_CVA6_INDEX` name
//! a built `index.json`). Slang-backed tests skip with a message if slang is absent.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::builtin_presets;
use rtlv_render::frame::{self, FrameOptions};
use rtlv_render::labels;
use rtlv_render::lod::kind;
use rtlv_render::scene::{ItemKind, style};
use rtlv_render::{Camera, Id, Renderer, Scene, Theme};
use rtlv_scene::*;

struct Fx {
    _dir: Option<tempfile::TempDir>,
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
}

/// `top` with `a: src` driving `wires` inputs of `b: dst`, `inputs` boundary inputs into
/// `c: dst`, and `loose` boundary inputs connected to nothing. `dst` has a very long parameter.
fn synthetic(wires: usize, inputs: usize, loose: usize) -> Fx {
    const N: usize = 12;
    let leaf = |name: &str, dir: PortDir| {
        let mut m = ModuleDbBuilder::new(name);
        m.set_source_hash(hash_source(name.as_bytes()));
        let t = m.scalar(1, false);
        for k in 0..N {
            let port = format!("p{k}");
            let net = m.add_net(&port, t, 1, NetKind::Port, Loc::NONE);
            m.add_port(&port, dir, t, net, Loc::NONE);
        }
        if name == "dst" {
            let cfg = format!("21168'b{}", "10".repeat(10_584));
            m.add_param("CVA6Cfg", ParamKind::Param, t, &cfg, true);
            let ty = format!(
                "struct packed{{{}}}req_t",
                "logic a_long_field_name;".repeat(40)
            );
            m.add_param("req_t", ParamKind::Param, t, &ty, true);
        }
        m.build()
    };
    let src = leaf("src", PortDir::Output);
    let dst = leaf("dst", PortDir::Input);
    let child = |m: &ModuleDb| ChildRef::Resolved {
        key: m.key(),
        interface_hash: m.interface_hash(),
    };
    let mut b = ModuleDbBuilder::new("top");
    b.set_source_hash(hash_source(b"top"));
    let t = b.scalar(1, false);
    let a = b.add_instance("a", child(&src), &[], "", Loc::NONE);
    let d = b.add_instance("b", child(&dst), &[], "", Loc::NONE);
    let c = b.add_instance("c", child(&dst), &[], "", Loc::NONE);
    let whole = |net| {
        [NetSlice {
            net,
            msb: 0,
            lsb: 0,
        }]
    };
    for k in 0..wires {
        let n = b.add_net(&format!("w{k}"), t, 1, NetKind::Wire, Loc::NONE);
        b.connect(a, PortId(k as u32), &whole(n));
        b.connect(d, PortId(k as u32), &whole(n));
    }
    for k in 0..inputs {
        let name = format!("in{k}");
        let n = b.add_net(&name, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(&name, PortDir::Input, t, n, Loc::NONE);
        b.connect(c, PortId(k as u32), &whole(n));
    }
    for k in 0..loose {
        let name = format!("nc{k}");
        let n = b.add_net(&name, t, 1, NetKind::Port, Loc::NONE);
        b.add_port(&name, PortDir::Input, t, n, Loc::NONE);
    }
    let top = b.build();
    let dir = tempfile::tempdir().unwrap();
    for m in [&src, &dst, &top] {
        m.write_to(module_file(dir.path(), &m.key())).unwrap();
    }
    let index = dir.path().join("index.json");
    DesignIndex::new("test", &[("top", top.key())])
        .write_to(&index)
        .unwrap();
    let design = Arc::new(Design::open(&index).unwrap());
    Fx {
        _dir: Some(dir),
        design,
    }
}

fn wires_of(s: &Scene, k: u32) -> BTreeSet<u32> {
    s.edges
        .iter()
        .filter(|e| e.kind as u32 == k && e.id != 0)
        .map(|e| e.id)
        .collect()
}

/// Boundary tags and boxes of the fitted view of a `w` x `h` canvas that show no name.
fn unnamed(s: &Scene, w: f32, h: f32) -> Vec<String> {
    let cam = Camera::new(s, [w, h]);
    let fp = frame::compute(s, &cam, &FrameOptions::default());
    let shown: BTreeSet<u32> = labels::place(s, &cam, &fp.params)
        .iter()
        .filter(|l| s.text_runs[l.run].keep)
        .map(|l| s.text_runs[l.run].id)
        .collect();
    s.rects
        .iter()
        .filter(|r| matches!(r.style, style::TAG | style::CARD) && !shown.contains(&r.id))
        .map(|r| s.items[r.id as usize].name.clone())
        .collect()
}

fn pills(s: &Scene) -> BTreeSet<String> {
    s.text_runs
        .iter()
        .filter(|t| t.pill)
        .map(|t| t.text.clone())
        .collect()
}

fn texts(s: &Scene) -> BTreeSet<String> {
    s.text_runs.iter().map(|t| t.text.clone()).collect()
}

/// Every wire starts and ends at the centre of a pin and runs without gaps.
fn check_attached(sc: &ModuleScene) -> usize {
    let s = &sc.render_scene;
    let pins: Vec<(f32, f32)> = s
        .rects
        .iter()
        .filter(|r| matches!(r.style, style::PORT | style::SOCKET))
        .map(|r| (r.rect[0] + r.rect[2] * 0.5, r.rect[1] + r.rect[3] * 0.5))
        .collect();
    let at_pin = |x: f32, y: f32| {
        pins.iter()
            .any(|p| (p.0 - x).abs() < 0.05 && (p.1 - y).abs() < 0.05)
    };
    let ids: BTreeSet<u32> = wires_of(s, kind::SIGNAL_EDGE)
        .union(&wires_of(s, kind::BUNDLE_EDGE))
        .copied()
        .filter(|&i| {
            matches!(
                s.items[i as usize].kind,
                ItemKind::Edge | ItemKind::BundleEdge
            )
        })
        .filter(|&i| !matches!(sc.ids.get(Id(i)), Some(IdTarget::Net { rail: true, .. })))
        .collect();
    for &id in &ids {
        let segs: Vec<_> = s
            .edges
            .iter()
            .filter(|e| e.id == id && e.kind as u32 != kind::CHIP)
            .collect();
        let (a, b) = (segs[0], segs[segs.len() - 1]);
        assert!(
            at_pin(a.p[0], a.p[1]),
            "wire {id} starts in the air: {:?}",
            a.p
        );
        assert!(
            at_pin(b.p[2], b.p[3]),
            "wire {id} ends in the air: {:?}",
            b.p
        );
        for w in segs.windows(2) {
            assert!((w[0].p[2] - w[1].p[0]).abs() + (w[0].p[3] - w[1].p[1]).abs() < 0.01);
        }
    }
    ids.len()
}

#[test]
fn more_than_six_wires_between_two_boxes_merge_six_do_not() {
    let fx = synthetic(6, 6, 6);
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    assert!(sc.merges().is_empty(), "{:?}", sc.merges());
    assert_eq!(wires_of(&sc.render_scene, kind::SIGNAL_EDGE).len(), 12);
    assert!(wires_of(&sc.render_scene, kind::BUNDLE_EDGE).is_empty());
    assert!(texts(&sc.render_scene).contains("nc5"));

    let fx = synthetic(7, 9, 7);
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let s = &sc.render_scene;
    assert!(
        wires_of(s, kind::SIGNAL_EDGE)
            .iter()
            .all(|&i| s.items[i as usize].kind != ItemKind::Edge
                || matches!(sc.ids.get(Id(i)), Some(IdTarget::Net { rail: true, .. })))
    );
    assert_eq!(wires_of(s, kind::BUNDLE_EDGE).len(), 2);
    assert_eq!(
        pills(s),
        ["7 signals".to_string(), "9 signals".to_string()].into()
    );
    let t = texts(s);
    for want in ["9 inputs", "7 unused inputs", "7 signals", "9 signals"] {
        assert!(t.contains(want), "`{want}` missing: {t:?}");
    }
    assert!(!t.contains("in3") && !t.contains("nc3") && !t.contains("p3"));
    assert_eq!(sc.merges().len(), 3);
    check_attached(&sc);
    // a grouped boundary gets tags tall enough to be read far out
    let tag = sc.item_rect("in:group:c").unwrap();
    assert_eq!(tag[3], 34.0);
    assert!(sc.item_rect("in:group:<unwired>").is_some());
}

#[test]
fn a_merged_wire_traces_lists_expands_and_merges_again() {
    let fx = synthetic(8, 0, 0);
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    let wire = Id(*wires_of(&sc.render_scene, kind::BUNDLE_EDGE)
        .first()
        .unwrap());
    let merge = sc.merged(wire).unwrap();
    assert_eq!(merge.label, "8 signals: a -> b");
    assert_eq!(merge.nets.len(), 8);
    let info = sc.info(wire).unwrap();
    assert_eq!(info.members.len(), 8);
    assert!(info.members.contains(&"w5".to_string()));
    let trace = sc.trace(wire).unwrap();
    assert!(trace.contains(wire) && trace.loads >= 8, "{trace:?}");
    assert_eq!(sc.expand_keys(wire), vec![merge.key.clone()]);
    // the connector on either box means the same merge, and lists that box's ports
    let connectors: Vec<Id> = (1..sc.ids.len() as u32)
        .map(Id)
        .filter(|i| matches!(sc.ids.get(*i), Some(IdTarget::Bundle { .. })))
        .collect();
    assert_eq!(connectors.len(), 2);
    for &c in &connectors {
        assert_eq!(sc.merged(c).unwrap(), merge);
        assert_eq!(sc.expand_keys(c), vec![merge.key.clone()]);
        assert_eq!(sc.info(c).unwrap().members.len(), 8);
        assert!(sc.trace(c).unwrap().contains(wire));
    }
    let refs = sc.port_refs(&[wire]);
    assert_eq!(
        refs.iter()
            .map(|r| (r.def_name.as_str(), r.ports.len()))
            .collect::<Vec<_>>(),
        [("src", 8), ("dst", 8)]
    );

    assert!(b.toggle(&merge.key));
    let open = b.build_scene(&fx.root()).unwrap();
    let s = &open.render_scene;
    assert!(wires_of(s, kind::BUNDLE_EDGE).is_empty());
    let single = wires_of(s, kind::SIGNAL_EDGE);
    assert_eq!(single.len(), 8);
    let one = Id(*single.first().unwrap());
    assert_eq!(open.expanded_merge(one), Some(merge.key.clone()));
    assert!(
        open.merges()
            .iter()
            .all(|m| m.expanded && m.nets.len() == 8)
    );
    assert_eq!(
        open.port_refs(&[one])
            .iter()
            .map(|r| r.ports.len())
            .collect::<Vec<_>>(),
        [1, 1]
    );
    assert!(!b.toggle(&merge.key));
    assert_eq!(b.build_scene(&fx.root()).unwrap().merges(), sc.merges());
}

#[test]
fn long_parameters_do_not_widen_cards() {
    let fx = synthetic(1, 0, 0);
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let t = texts(&sc.render_scene);
    assert!(t.contains("CVA6Cfg=21168 bits"), "{t:?}");
    assert!(t.contains("req_t=struct (40 fields)"), "{t:?}");
    for m in &sc.render_scene.modules[2..] {
        assert!(m.rect[2] <= 400.0, "{} is {} wide", m.name, m.rect[2]);
    }
    // the full value stays available to the info panel
    let id = sc.box_ids()[2];
    assert!(sc.info(id).unwrap().params[0].1.len() > 21_000);
}

#[test]
fn dragged_items_keep_their_place_persist_and_reset() {
    let fx = synthetic(3, 3, 0);
    let b = fx.builder();
    let auto = b.build_scene(&fx.root()).unwrap();
    let def = auto.def_name().to_string();
    assert_eq!(def, "top");
    let keys: BTreeSet<&str> = auto.movable().iter().map(|m| m.0.as_str()).collect();
    assert_eq!(keys, ["a", "b", "c", "in:in0", "in:in1", "in:in2"].into());
    // any id of a box drags the box; wires drag nothing
    let a = auto.box_ids()[1];
    assert_eq!(auto.drag_key(a), Some("a"));
    let pin = auto.ids.port_id(Some(InstId(0)), PortId(0)).unwrap();
    assert_eq!(auto.drag_key(pin), Some("a"));
    let wire = Id(*wires_of(&auto.render_scene, kind::SIGNAL_EDGE)
        .first()
        .unwrap());
    assert_eq!(auto.drag_key(wire), None);
    let wires = check_attached(&auto);
    assert_eq!(wires, 6);

    let r = auto.item_rect("a").unwrap();
    let to = [r[0] - 500.0, r[1] + 700.0];
    let live = auto.moved("a", to);
    assert!(live.render_scene.live && !auto.render_scene.live);
    assert_eq!(live.item_rect("a").unwrap()[..2], to);
    assert_eq!(live.item_rect("b"), auto.item_rect("b"));
    assert_eq!(check_attached(&live), wires);
    // same ids, so selection survives the drag
    assert_eq!(live.ids.len(), auto.ids.len());
    assert_eq!(live.drag_key(a), Some("a"));
    // the frame grows around the moved box, nothing else shifts
    let f = live.render_scene.modules[1].rect;
    let m = live.item_rect("a").unwrap();
    assert!(f[0] < m[0] && f[1] < m[1] && f[1] + f[3] > m[1] + m[3] && f[0] + f[2] > m[0] + m[2]);
    // a boundary tag moves on its own
    let tag = auto.item_rect("in:in1").unwrap();
    let both = live.moved("in:in1", [tag[0] + 40.0, tag[1] - 300.0]);
    assert_eq!(both.item_rect("in:in1").unwrap()[1], tag[1] - 300.0);
    assert_eq!(both.item_rect("in:in0"), auto.item_rect("in:in0"));
    assert_eq!(check_attached(&both), wires);

    for (k, p) in both.positions() {
        b.set_position(&def, k, *p);
    }
    b.set_position(&def, "no_such_instance", [1.0, 2.0]);
    let kept = b.build_scene(&fx.root()).unwrap();
    assert!(!kept.render_scene.live);
    assert_eq!(kept.item_rect("a"), both.item_rect("a"));
    assert_eq!(kept.item_rect("in:in1"), both.item_rect("in:in1"));
    assert_eq!(
        b.stats().layouts_computed,
        1,
        "positions need no new layout"
    );

    // project file round trip
    let dir = tempfile::tempdir().unwrap();
    assert!(Arrangement::load(dir.path()).unwrap().is_empty());
    b.arrangement().save(dir.path()).unwrap();
    assert!(dir.path().join(LAYOUT_FILE).is_file());
    let again = fx.builder();
    again.set_arrangement(Arrangement::load(dir.path()).unwrap());
    assert_eq!(again.arrangement(), b.arrangement());
    let restored = again.build_scene(&fx.root()).unwrap();
    assert_eq!(restored.render_scene.rects, kept.render_scene.rects);
    assert_eq!(restored.render_scene.edges, kept.render_scene.edges);
    assert!(Arrangement::from_json("{\"version\":1,\"modules\":{\"t\":{\"a\":[1]}}}").is_err());
    assert!(Arrangement::from_json("nonsense").is_err());

    assert!(b.reset_positions(&def));
    let reset = b.build_scene(&fx.root()).unwrap();
    assert_eq!(reset.render_scene.rects, auto.render_scene.rects);
    assert_eq!(reset.render_scene.edges, auto.render_scene.edges);
    b.arrangement().save(dir.path()).unwrap();
    assert!(!dir.path().join(LAYOUT_FILE).exists());
}

#[test]
fn selections_name_modules_and_ports() {
    let fx = synthetic(2, 2, 0);
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let all = sc.module_ports();
    assert_eq!(
        all.iter()
            .map(|m| (m.inst_name.as_str(), m.def_name.as_str(), m.ports.len()))
            .collect::<Vec<_>>(),
        [
            ("top", "top", 2),
            ("a", "src", 12),
            ("b", "dst", 12),
            ("c", "dst", 12)
        ]
    );
    assert_eq!(all[0].ports[0].dir, Some(PortDir::Input));
    assert_eq!(all[1].ports[0].dir, Some(PortDir::Output));

    let pin = sc.ids.port_id(Some(InstId(0)), PortId(1)).unwrap();
    let tag = sc.ids.port_id(None, PortId(0)).unwrap();
    let refs = sc.port_refs(&[pin, tag, sc.box_ids()[1], Id(0), Id(9999)]);
    assert_eq!(refs.len(), 2);
    assert_eq!(
        (refs[0].inst, refs[0].ports.clone()),
        (None, vec!["in0".to_string()])
    );
    assert_eq!(
        (refs[1].def_name.as_str(), refs[1].ports.clone()),
        ("src", vec!["p1".to_string()])
    );

    // rubber band over everything: pins, tags and wires, never boxes
    let f = sc.render_scene.modules[1].rect;
    let picked = sc.select_in_rect(f);
    assert!(picked.contains(&pin) && picked.contains(&tag));
    assert!(sc.box_ids().iter().all(|b| !picked.contains(b)));
    let by_def: BTreeMap<String, usize> = sc
        .port_refs(&picked)
        .into_iter()
        .map(|r| (format!("{}:{:?}", r.def_name, r.inst), r.ports.len()))
        .collect();
    // every pin on screen, wired or not
    assert_eq!(by_def.values().sum::<usize>(), 2 + 3 * 12, "{by_def:?}");
}

// ------------------------------------------------------------------ real designs and snapshots

fn mini_riscv() -> Option<Fx> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mini_riscv");
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(
        &SlangConfig {
            files,
            top: Some("rv_top".into()),
            ..Default::default()
        },
        dir.path(),
    )
    .expect("build_design");
    let design = Arc::new(Design::open(&out.index_path).unwrap());
    Some(Fx {
        _dir: Some(dir),
        design,
    })
}

fn external(var: &str) -> Option<Fx> {
    let Ok(index) = std::env::var(var) else {
        eprintln!("SKIP: {var} not set");
        return None;
    };
    Some(Fx {
        _dir: None,
        design: Arc::new(Design::open(index).unwrap()),
    })
}

/// Drags every box of `sc` along a path; returns the slowest average frame in milliseconds.
fn drag_every_box(name: &str, sc: &ModuleScene) -> f64 {
    let mut worst = 0.0f64;
    let boxes: Vec<(String, [f32; 4])> = sc
        .movable()
        .iter()
        .filter(|m| !m.0.contains(':'))
        .map(|m| (m.0.clone(), m.2))
        .collect();
    for (key, r) in &boxes {
        let t = Instant::now();
        let mut last = None;
        for k in 0..30 {
            let at = [
                r[0] + 11.0 * k as f32 - 150.0,
                r[1] + 19.0 * k as f32 - 200.0,
            ];
            last = Some(sc.moved(key, at));
        }
        let each = t.elapsed().as_secs_f64() * 1000.0 / 30.0;
        check_attached(&last.unwrap());
        worst = worst.max(each);
    }
    eprintln!(
        "{name}: {} boxes, slowest drag {worst:.2} ms/frame",
        boxes.len()
    );
    worst
}

#[test]
fn live_drag_is_fast_enough_on_mini_riscv_and_ibex() {
    let limit = if cfg!(debug_assertions) { 250.0 } else { 16.0 };
    if let Some(fx) = mini_riscv() {
        let b = fx.builder();
        let root = b.build_root().unwrap();
        let core = b
            .build_scene(&fx.design.resolve("rv_top.u_core").unwrap().hier)
            .unwrap();
        check_attached(&root);
        check_attached(&core);
        assert!(drag_every_box("mini_riscv rv_top", &root) < limit);
        assert!(drag_every_box("mini_riscv u_core", &core) < limit);
    }
    if let Some(fx) = external("RTLV_IBEX_INDEX") {
        let b = fx.builder();
        let top = b.build_root().unwrap();
        assert!(drag_every_box("ibex_top", &top) < limit);
        // no side of the root is a long column of tags, and it fits legibly
        for side in ["in:", "out:"] {
            let n = top
                .movable()
                .iter()
                .filter(|m| m.0.starts_with(side))
                .count();
            assert!(n <= 8, "{n} tags on {side}");
        }
        // every block and boundary tag is named, also in the app's default canvas
        for (w, h) in [(1100.0, 770.0), (724.0, 772.0)] {
            let missing = unnamed(&top.render_scene, w, h);
            assert!(missing.is_empty(), "{w}x{h}: {missing:?}");
        }
        let core = b
            .build_scene(&fx.design.resolve("ibex_top.u_ibex_core").unwrap().hier)
            .unwrap();
        drag_every_box("ibex u_ibex_core (informative)", &core);
        // the largest module of the core is still read as a whole on a 1400x850 canvas
        let s = &core.render_scene;
        let missing = unnamed(s, 1400.0, 850.0);
        assert!(missing.is_empty(), "{missing:?}");
        assert!(Camera::new(s, [1400.0, 850.0]).fit_zoom(s.modules[1].rect) >= core.legible_zoom());
        // on a narrow canvas the first view stays legible and is panned instead
        let mut cam = Camera::new(s, [724.0, 772.0]);
        assert!(!cam.fit_legible(s));
        while cam.update(0.05) {}
        assert!((cam.zoom - core.legible_zoom()).abs() < 1e-4);
        let fp = frame::compute(s, &cam, &FrameOptions::default());
        let shown: BTreeSet<u32> = labels::place(s, &cam, &fp.params)
            .iter()
            .map(|l| s.text_runs[l.run].id)
            .collect();
        let view = cam.visible_aabb(0.0);
        for r in s.rects.iter().filter(|r| r.style == style::TAG) {
            let [x, y, w, h] = r.rect;
            if x >= view[0] && x + w <= view[2] && y >= view[1] && y + h <= view[3] {
                assert!(shown.contains(&r.id), "{}", s.items[r.id as usize].name);
            }
        }
    }
}

fn save_png(dir: &str, name: &str, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(dir).unwrap();
    let file = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// Writes `t12-*.png`. Skipped unless `RTLV_SNAP_DIR` is set.
#[test]
fn snapshots() {
    let Ok(dir) = std::env::var("RTLV_SNAP_DIR") else {
        return;
    };
    let Ok(mut r) = Renderer::new_headless(1100, 770, std::env::var("RTLV_GPU").is_err()) else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    r.set_transitions_enabled(false);
    let shot = |r: &mut Renderer, name: &str, s: &Scene, cam: &Camera, theme: &Theme| {
        r.render(s, cam, theme).unwrap();
        save_png(&dir, name, 1100, 770, &r.read_rgba().unwrap());
    };
    let fit = |s: &Scene| Camera::new(s, [1100.0, 770.0]);
    let dark = Theme::dark();
    if let Some(fx) = external("RTLV_IBEX_INDEX") {
        let b = fx.builder();
        let top = b.build_root().unwrap();
        let s = &top.render_scene;
        shot(&mut r, "t12-ibex-top-dark", s, &fit(s), &dark);
        shot(&mut r, "t12-ibex-top-light", s, &fit(s), &Theme::light());
        let rect = top.item_rect("core_clock_gate_i").unwrap();
        let core = top.item_rect("u_ibex_core").unwrap();
        let moved = top
            .moved(
                "core_clock_gate_i",
                [core[0] - 90.0, core[1] + core[3] - rect[3] + 20.0],
            )
            .moved("gen_regfile_ff.register_file_i", [core[0] + 480.0, core[1]]);
        let s = &moved.render_scene;
        shot(&mut r, "t12-ibex-top-moved-dark", s, &fit(s), &dark);
        // multi-selection with a rubber band over the boundary inputs
        let s = &top.render_scene;
        let cam = fit(s);
        let tags: Vec<[f32; 4]> = top
            .movable()
            .iter()
            .filter(|m| m.0.starts_with("in:"))
            .map(|m| m.2)
            .collect();
        let (x, y) = (tags[0][0] - 12.0, tags[0][1] - 12.0);
        let end = tags[2];
        let band = [x, y, end[2] + 30.0, end[1] + end[3] - y + 4.0];
        r.set_selection_set(&top.select_in_rect(band).into_iter().collect());
        let p = cam.project(glam::Vec2::new(band[0], band[1]));
        r.set_rubber_band(Some([p.x, p.y, band[2] * cam.zoom, band[3] * cam.zoom]));
        shot(&mut r, "t12-ibex-top-select-dark", s, &cam, &dark);
        r.set_rubber_band(None);
        r.set_selection_set(&Default::default());
        // trace of a merged wire
        let wire = Id(*wires_of(s, kind::BUNDLE_EDGE)
            .iter()
            .find(|&&i| top.merged(Id(i)).is_some())
            .unwrap());
        r.set_highlight(&top.trace(wire).unwrap().ids().collect());
        shot(&mut r, "t12-ibex-top-trace-dark", s, &cam, &dark);
        r.set_highlight(&Default::default());
        let mut near = cam.clone();
        near.zoom = 1.1;
        near.target = glam::Vec2::new(core[0], core[1] + core[3] - 120.0);
        shot(&mut r, "t12-ibex-top-near-dark", s, &near, &dark);
        let id = b
            .build_scene(
                &fx.design
                    .resolve("ibex_top.u_ibex_core.id_stage_i")
                    .unwrap()
                    .hier,
            )
            .unwrap();
        let s = &id.render_scene;
        shot(&mut r, "t12-ibex-id-stage-dark", s, &fit(s), &dark);
        let core = b
            .build_scene(&fx.design.resolve("ibex_top.u_ibex_core").unwrap().hier)
            .unwrap();
        let s = &core.render_scene;
        shot(&mut r, "t12-ibex-core-dark", s, &fit(s), &dark);
        for (name, w, h, legible) in [
            ("t12-ibex-core-fit-1400x850", 1400u32, 850u32, false),
            ("t12-ibex-core-fit-724", 724, 772, false),
            ("t12-ibex-core-initial-724", 724, 772, true),
        ] {
            r.resize(w, h);
            let mut cam = Camera::new(s, [w as f32, h as f32]);
            if legible {
                cam.fit_legible(s);
                while cam.update(0.05) {}
            }
            r.render(s, &cam, &dark).unwrap();
            save_png(&dir, name, w, h, &r.read_rgba().unwrap());
        }
        r.resize(1100, 770);
    }
    if let Some(fx) = external("RTLV_CVA6_INDEX") {
        let top = fx.builder().build_root().unwrap();
        let s = &top.render_scene;
        shot(&mut r, "t12-cva6-top-dark", s, &fit(s), &dark);
    }
    if let Some(fx) = mini_riscv() {
        let b = fx.builder();
        let core = b
            .build_scene(&fx.design.resolve("rv_top.u_core").unwrap().hier)
            .unwrap();
        let s = &core.render_scene;
        shot(&mut r, "t12-riscv-core-dark", s, &fit(s), &dark);
        let boxes: Vec<_> = core
            .movable()
            .iter()
            .filter(|m| !m.0.contains(':'))
            .map(|m| (m.0.clone(), m.2))
            .collect();
        let (k, q) = &boxes[0];
        let moved = core.moved(k, [q[0] - 190.0, q[1] + 300.0]);
        let s = &moved.render_scene;
        shot(&mut r, "t12-riscv-core-moved-dark", s, &fit(s), &dark);
    }
}
