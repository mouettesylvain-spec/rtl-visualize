//! T9a visual contract on real fixtures: labels never overlap or leave their boxes at any zoom,
//! a collapsed bundle connection is exactly one thick wire, and headless snapshots
//! (`RTLV_SNAP_DIR=<dir>`). Slang-backed tests skip with a message if slang is absent.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::builtin_presets;
use rtlv_render::frame::{self, FrameOptions};
use rtlv_render::labels::{self, Label, overlaps};
use rtlv_render::lod::kind;
use rtlv_render::scene::{ItemKind, RectInst, seg, style};
use rtlv_render::{Camera, Renderer, Scene, Theme};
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
    /// The root and every resolvable instance path below it.
    fn all_paths(&self) -> Vec<HierPath> {
        let mut out = vec![self.root()];
        let mut i = 0;
        while i < out.len() {
            let h = out[i].clone();
            i += 1;
            let chain = self.design.module_chain(&h).unwrap();
            let Some(Some(key)) = chain.last() else {
                continue;
            };
            let db = self.design.module(key).unwrap();
            for (k, inst) in db.instances.iter().enumerate() {
                if matches!(inst.child, ChildRef::Resolved { .. }) {
                    let mut c = h.clone();
                    c.insts.push(InstId(k as u32));
                    out.push(c);
                }
            }
        }
        out
    }
}

fn build(files: &[String], top: &str) -> Option<Fx> {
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
    build(&v, "rv_top")
}

fn axi_ahb() -> Option<Fx> {
    build(&["axi_ahb/axi_ahb.sv".into()], "ax_top")
}

fn apb() -> Option<Fx> {
    build(&["apb_prefixed/apb.sv".into()], "ap_top")
}

fn inside(inner: [f32; 4], outer: [f32; 4], tol: f32) -> bool {
    inner[0] >= outer[0] - tol
        && inner[1] >= outer[1] - tol
        && inner[0] + inner[2] <= outer[0] + outer[2] + tol
        && inner[1] + inner[3] <= outer[1] + outer[3] + tol
}

/// Visible labels of `scene` under `cam`.
fn visible(scene: &Scene, cam: &Camera) -> Vec<Label> {
    let fp = frame::compute(scene, cam, &FrameOptions::default());
    labels::place(scene, cam, &fp.params)
}

fn check_labels(what: &str, scene: &Scene, cam: &Camera) -> usize {
    let list = visible(scene, cam);
    let zoom = cam.zoom / cam.pixels_per_point();
    let cards: Vec<&RectInst> = scene
        .rects
        .iter()
        .filter(|r| matches!(r.style, style::CARD | style::GHOST | style::TAG))
        .collect();
    for (i, a) in list.iter().enumerate() {
        let t = &scene.text_runs[a.run];
        // inside its own box (floating pills define their own box)
        if t.min_px == 0.0 && t.clip[2] > 0.0 {
            let clip = labels::to_screen(cam, t.clip);
            assert!(
                inside(a.rect, clip, 1.5),
                "{what} @{zoom}: `{}` {:?} leaves its box {clip:?}",
                t.text,
                a.rect
            );
        }
        // floating pills never cover a box
        if t.min_px > 0.0 {
            for c in &cards {
                let s = labels::to_screen(cam, c.rect);
                assert!(
                    !overlaps(a.area(), s, 1.0),
                    "{what} @{zoom}: pill `{}` over a box",
                    t.text
                );
            }
        }
        for b in &list[i + 1..] {
            // the line box includes the descender / ascender margin: 1 px of slack
            assert!(
                !overlaps(a.area(), b.area(), 1.0),
                "{what} @{zoom}: `{}` {:?} overlaps `{}` {:?}",
                t.text,
                a.area(),
                scene.text_runs[b.run].text,
                b.area()
            );
        }
    }
    list.len()
}

/// Cameras over a scene: fitted, a zoom ladder, and close-ups of every box.
fn cameras(scene: &Scene, ppp: f32) -> Vec<Camera> {
    let view = [1600.0 * ppp, 1000.0 * ppp];
    let base = Camera::with_pixels_per_point(scene, view, ppp);
    let mut out = vec![base.clone()];
    for z in [
        0.2, 0.35, 0.45, 0.52, 0.56, 0.6, 0.66, 0.72, 0.85, 1.0, 1.3, 2.0, 3.5, 8.0,
    ] {
        let mut c = base.clone();
        c.zoom = z * ppp;
        out.push(c);
    }
    for m in scene.modules.iter().skip(2) {
        let mut c = base.clone();
        c.dive_to(scene, m.id);
        while c.is_animating() {
            c.update(0.05);
        }
        out.push(c.clone());
        c.zoom = 4.0 * ppp;
        out.push(c);
    }
    out
}

#[test]
fn no_label_overlaps_or_leaves_its_box_at_any_zoom() {
    for (name, fx) in [
        ("mini_riscv", mini_riscv()),
        ("axi_ahb", axi_ahb()),
        ("apb", apb()),
    ] {
        let Some(fx) = fx else { return };
        let b = fx.builder();
        let mut total = 0;
        for p in fx.all_paths() {
            let sc = b.build_scene(&p).unwrap();
            let s = &sc.render_scene;
            let what = format!("{name} {}", s.modules[1].name);
            for ppp in [1.0, 1.5, 2.0] {
                for cam in cameras(s, ppp) {
                    total += check_labels(&what, s, &cam);
                }
            }
        }
        assert!(total > 1000, "{name}: {total} labels checked");
    }
}

#[test]
fn labels_stay_legible_at_the_fitted_view() {
    let Some(fx) = mini_riscv() else { return };
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let s = &sc.render_scene;
    let cam = Camera::new(s, [1600.0, 1000.0]);
    let shown: BTreeSet<&str> = visible(s, &cam)
        .iter()
        .map(|l| s.text_runs[l.run].text.as_str())
        .collect();
    for want in ["rv_top", "u_core", "u_bridge", "u_xbar", "APB \u{b7} 8"] {
        assert!(shown.contains(want), "`{want}` missing: {shown:?}");
    }
    // every box is named, whatever the zoom
    for z in [0.3, 0.45, 0.8, 1.5] {
        let mut c = cam.clone();
        c.zoom = z;
        c.viewport = glam::Vec2::new(6000.0, 4000.0);
        let shown: BTreeSet<&str> = visible(s, &c)
            .iter()
            .map(|l| s.text_runs[l.run].text.as_str())
            .collect();
        for m in s.modules.iter().skip(2) {
            assert!(shown.contains(m.name.as_str()), "{} at {z}", m.name);
        }
    }
}

/// Every segment run of wire `id`, checked to be one connected path.
fn is_one_path(s: &Scene, id: u32) -> bool {
    let segs: Vec<_> = s.edges.iter().filter(|e| e.id == id).collect();
    !segs.is_empty()
        && segs
            .windows(2)
            .all(|w| (w[0].p[2] - w[1].p[0]).abs() + (w[0].p[3] - w[1].p[1]).abs() < 0.01)
}

fn check_one_wire(sc: &ModuleScene) -> usize {
    let s = &sc.render_scene;
    let bundled = sc.bundled_edges();
    let wires: BTreeSet<u32> = s
        .edges
        .iter()
        .filter(|e| e.kind as u32 == kind::BUNDLE_EDGE)
        .map(|e| e.id)
        .collect();
    assert_eq!(wires.len(), bundled.len(), "one thick wire per connection");
    // one connection per unordered pair of connectors: never one wire per direction
    let pairs: BTreeSet<[&str; 2]> = bundled
        .iter()
        .map(|(_, a, b)| {
            let mut p = [a.as_str(), b.as_str()];
            p.sort_unstable();
            p
        })
        .collect();
    assert_eq!(pairs.len(), bundled.len(), "{bundled:?}");
    let thick = s
        .edges
        .iter()
        .filter(|e| wires.contains(&e.id))
        .map(|e| e.width)
        .fold(f32::MAX, f32::min);
    let thin = s
        .edges
        .iter()
        .filter(|e| !wires.contains(&e.id))
        .map(|e| e.width)
        .fold(0.0, f32::max);
    assert!(
        wires.is_empty() || thick >= 2.0 * thin,
        "thick {thick} vs {thin}"
    );
    for &id in &wires {
        assert_eq!(
            s.items[id as usize].kind,
            ItemKind::BundleEdge,
            "{}",
            s.items[id as usize].name
        );
        assert!(
            is_one_path(s, id),
            "wire {} is split",
            s.items[id as usize].name
        );
        let labels = s.text_runs.iter().filter(|t| t.id == id && t.pill).count();
        assert_eq!(labels, 1, "{}", s.items[id as usize].name);
        // no member lanes: the nets of the connection appear on no other wire between its ends
        let Some(IdTarget::Edge { .. }) = sc.ids.get(rtlv_render::Id(id)) else {
            panic!("bundle wire without a group");
        };
        let info = sc.info(rtlv_render::Id(id)).unwrap();
        let name = |i: u32| s.items[i as usize].name.clone();
        let twins = s
            .edges
            .iter()
            .filter(|e| e.id != id && e.id != 0 && info.members.contains(&name(e.id)))
            .filter(|e| {
                let mine: Vec<_> = s.edges.iter().filter(|m| m.id == id).collect();
                let other: Vec<_> = s.edges.iter().filter(|m| m.id == e.id).collect();
                let ends = |v: &[&rtlv_render::scene::EdgeInst]| {
                    (
                        [v[0].p[0], v[0].p[1]],
                        [v[v.len() - 1].p[2], v[v.len() - 1].p[3]],
                    )
                };
                ends(&mine) == ends(&other)
            })
            .count();
        assert_eq!(twins, 0, "extra lanes beside {}", name(id));
    }
    wires.len()
}

#[test]
fn a_collapsed_bundle_connection_is_exactly_one_thick_wire() {
    let Some(fx) = apb() else { return };
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    assert_eq!(check_one_wire(&sc), 3);
    let s = &sc.render_scene;
    let mut pills: Vec<&str> = s
        .text_runs
        .iter()
        .filter(|t| t.pill)
        .map(|t| t.text.as_str())
        .collect();
    pills.sort_unstable();
    assert_eq!(pills, ["APB \u{b7} 1", "APB \u{b7} 7", "APB \u{b7} 7"]);
    // both directions of u_m <-> u_br travel on the same wire
    let straight_or_curved = s.edges.iter().filter(|e| e.shape == seg::ARC).count();
    assert!(straight_or_curved > 0, "corners are rounded");

    // expanding the master bundle shows its members as individual wires
    let id = s
        .items
        .iter()
        .position(|i| i.kind == ItemKind::Bundle && i.name == "u0")
        .map(|i| rtlv_render::Id(i as u32))
        .unwrap();
    let key = sc.expand_keys(id)[0].clone();
    let signal_wires = |s: &Scene| {
        s.edges
            .iter()
            .filter(|e| e.kind as u32 == kind::SIGNAL_EDGE)
            .map(|e| e.id)
            .collect::<BTreeSet<_>>()
            .len()
    };
    let before = signal_wires(s);
    b.toggle(&key);
    let open = b.build_scene(&fx.root()).unwrap();
    assert!(check_one_wire(&open) < 3);
    assert!(
        signal_wires(&open.render_scene) >= before + 8,
        "{} -> {}",
        before,
        signal_wires(&open.render_scene)
    );
    assert!(
        open.render_scene
            .text_runs
            .iter()
            .any(|t| t.text == "u0_penable")
    );

    let Some(fx) = axi_ahb() else { return };
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    assert!(check_one_wire(&sc) >= 2);
    assert!(
        sc.render_scene
            .text_runs
            .iter()
            .any(|t| t.pill && t.text.starts_with("AXI")),
    );
    let Some(fx) = mini_riscv() else { return };
    let b = fx.builder();
    for p in fx.all_paths() {
        check_one_wire(&b.build_scene(&p).unwrap());
    }
}

#[test]
fn module_boundary_ports_are_wired() {
    let Some(fx) = mini_riscv() else { return };
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let s = &sc.render_scene;
    let tag = s
        .items
        .iter()
        .position(|i| i.kind == ItemKind::Port && i.name == "gpio_o" && i.module == 1)
        .expect("boundary tag") as u32;
    let dot = s
        .rects
        .iter()
        .find(|r| r.id == tag && r.style == style::PORT)
        .unwrap()
        .rect;
    let (cx, cy) = (dot[0] + dot[2] * 0.5, dot[1] + dot[3] * 0.5);
    assert!(
        s.edges
            .iter()
            .any(|e| (e.p[2] - cx).abs() + (e.p[3] - cy).abs() < 0.1),
        "a wire ends at the gpio_o output"
    );
}

#[test]
fn a_module_without_instances_still_draws_its_ports() {
    let Some(fx) = apb() else { return };
    let sc = fx
        .builder()
        .build_scene(&fx.design.resolve("ap_top.u_s").unwrap().hier)
        .unwrap();
    let s = &sc.render_scene;
    let tags = s.rects.iter().filter(|r| r.style == style::TAG).count();
    assert!(tags >= 3, "{tags}");
    let cam = Camera::new(s, [1600.0, 1000.0]);
    let fp = frame::compute(s, &cam, &FrameOptions::default());
    assert!(fp.layer_visible[2]);
    assert!(s.layers.rects[2].len() >= tags);
}

/// Every pin dot / socket carries a label on its own side of its box.
fn check_pins_labelled(what: &str, s: &Scene) {
    for pin in s
        .rects
        .iter()
        .filter(|r| matches!(r.style, style::PORT | style::SOCKET))
    {
        let (cx, cy) = (
            pin.rect[0] + pin.rect[2] * 0.5,
            pin.rect[1] + pin.rect[3] * 0.5,
        );
        let labelled = s.text_runs.iter().any(|t| {
            t.id == pin.id
                && (t.pos[1] - cy).abs() < 1.0
                // same box, and nearer to this pin than to the opposite edge
                && cx >= t.clip[0] - 80.0
                && (t.pos[0] - cx).abs() <= (t.clip[2] * 0.5).max(110.0)
        });
        assert!(
            labelled,
            "{what}: pin of `{}` at ({cx}, {cy}) has no label",
            s.items[pin.id as usize].name
        );
    }
}

/// The pin dot a wire ends on.
fn pin_at(s: &Scene, p: [f32; 2]) -> Option<&RectInst> {
    s.rects.iter().find(|r| {
        matches!(r.style, style::PORT | style::SOCKET)
            && (r.rect[0] + r.rect[2] * 0.5 - p[0]).abs() < 0.1
            && (r.rect[1] + r.rect[3] * 0.5 - p[1]).abs() < 0.1
    })
}

/// `(source pin, target pin, colour token)` names of every ordinary wire.
fn thin_wires(s: &Scene) -> Vec<(String, String, u32)> {
    let mut by_id: std::collections::BTreeMap<u32, Vec<_>> = Default::default();
    for e in s
        .edges
        .iter()
        .filter(|e| e.kind as u32 == kind::SIGNAL_EDGE)
    {
        by_id.entry(e.id).or_default().push(e);
    }
    let name = |r: &RectInst| s.items[r.id as usize].name.clone();
    by_id
        .values()
        .filter_map(|v| {
            let a = pin_at(s, [v[0].p[0], v[0].p[1]])?;
            let last = v[v.len() - 1];
            let b = pin_at(s, [last.p[2], last.p[3]])?;
            Some((name(a), name(b), v[0].accent as u32))
        })
        .collect()
}

#[test]
fn every_pin_is_labelled() {
    for (name, fx) in [
        ("mini_riscv", mini_riscv()),
        ("axi_ahb", axi_ahb()),
        ("apb", apb()),
    ] {
        let Some(fx) = fx else { return };
        let b = fx.builder();
        for p in fx.all_paths() {
            let sc = b.build_scene(&p).unwrap();
            check_pins_labelled(name, &sc.render_scene);
            // and with every bundle expanded one at a time
            for (i, it) in sc.render_scene.items.iter().enumerate() {
                if it.kind != ItemKind::Bundle {
                    continue;
                }
                for k in sc.expand_keys(rtlv_render::Id(i as u32)) {
                    b.toggle(&k);
                    let open = b.build_scene(&p).unwrap();
                    check_pins_labelled(name, &open.render_scene);
                    b.toggle(&k);
                }
            }
        }
    }
}

#[test]
fn a_lone_bundle_member_gets_its_own_pin_and_a_neutral_wire() {
    let Some(fx) = mini_riscv() else { return };
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let s = &sc.render_scene;
    // rv_top: assign halted = apb_pslverr;  (driven by u_xbar.m_pslverr)
    let wires = thin_wires(s);
    let halted = wires
        .iter()
        .find(|w| w.1 == "halted")
        .unwrap_or_else(|| panic!("{wires:?}"));
    assert_eq!((halted.0.as_str(), halted.2), ("m_pslverr", 0));
    assert!(s.text_runs.iter().any(|t| t.text == "m_pslverr"));
}

#[test]
fn rv_core_unwired_pins_say_why() {
    let Some(fx) = mini_riscv() else { return };
    let hier = fx.design.resolve("rv_top.u_core").unwrap().hier;
    let sc = fx.builder().build_scene(&hier).unwrap();
    let s = &sc.render_scene;
    let wires = thin_wires(s);
    let has = |a: &str, b: &str| wires.iter().any(|w| w.0 == a && w.1 == b);
    // direct connections, including `assign ext_y = ext_rsp.rd;`
    assert!(has("rs1", "raddr1"), "{wires:?}");
    assert!(has("rs2", "raddr2"), "{wires:?}");
    assert!(has("irq_ext", "irq_ext"), "{wires:?}");
    assert!(has("rsp", "ext_y"), "{wires:?}");
    let stubs: BTreeSet<&str> = s
        .text_runs
        .iter()
        .filter(|t| t.text.starts_with('\u{192}') || t.text == "const")
        .map(|t| t.text.as_str())
        .collect();
    for want in [
        "\u{192} alu_a",               // a = assign mux
        "\u{192} if_id_q.instr",       // field of a register
        "\u{192} id_ex_q.ctrl.alu_op", // nested field
        "\u{192} expr",                // we(wb_w.reg_wr & wb_w.valid)
        "\u{192} pc",                  // assign imem_addr = pc
        "\u{192} \u{2192} if_id_d",    // imem_rdata feeds a struct assignment
        "\u{192} ex_mem_q.alu_y",      // dmem_addr
        "const",                       // mret(1'b0)
    ] {
        assert!(stubs.contains(want), "missing `{want}`: {stubs:?}");
    }
    // never read anywhere: stays a plain open pin
    for unused in ["alu_zero", "csr_mepc", "dec_csr_addr"] {
        assert!(
            !stubs.iter().any(|t| t.ends_with(unused)),
            "{unused}: {stubs:?}"
        );
    }
    // a stub is the net: it can be inspected and traced
    let run = s
        .text_runs
        .iter()
        .find(|t| t.text == "\u{192} alu_a")
        .unwrap();
    let info = sc.info(rtlv_render::Id(run.id)).unwrap();
    assert_eq!((info.kind, info.name.as_str()), (InfoKind::Net, "alu_a"));
    assert!(
        info.members.iter().any(|m| m.contains("id_ex_q")),
        "{:?}",
        info.members
    );
    assert!(
        sc.trace(rtlv_render::Id(run.id))
            .unwrap()
            .contains(rtlv_render::Id(run.id))
    );
}

/// Every card, and every boundary tag, large enough on screen for a line of text shows its name
/// once, at a legible size and full strength.
fn check_names(what: &str, s: &Scene, cam: &Camera) -> usize {
    let ppp = cam.pixels_per_point();
    let zoom = cam.zoom / ppp;
    let list = visible(s, cam);
    let mut checked = 0;
    for r in &s.rects {
        if !matches!(r.style, style::CARD | style::GHOST | style::TAG) {
            continue;
        }
        let screen = labels::to_screen(cam, r.rect);
        // too small for any text
        if screen[3] < 7.6 * ppp || screen[2] < 20.0 * ppp {
            continue;
        }
        let name = &s.items[r.id as usize].name;
        let named: Vec<&Label> = list
            .iter()
            .filter(|l| s.text_runs[l.run].id == r.id && s.text_runs[l.run].keep)
            .collect();
        assert_eq!(named.len(), 1, "{what} @{zoom}: names of `{name}`");
        let l = named[0];
        let t = &s.text_runs[l.run];
        let shown = l.text.as_deref().unwrap_or(&t.text);
        assert!(l.alpha > 0.99, "{what} @{zoom}: `{name}` at {}", l.alpha);
        assert!(
            l.px >= labels::LEGIBLE_HI * ppp - 1e-3,
            "{what} @{zoom}: `{name}` {} px",
            l.px
        );
        let first = t.text.chars().next().unwrap();
        assert!(shown.starts_with(first), "{what} @{zoom}: `{shown}`");
        assert!(
            inside(l.rect, screen, 1.5),
            "{what} @{zoom}: `{name}` leaves its box"
        );
        checked += 1;
    }
    checked
}

#[test]
fn names_never_disappear_while_zooming() {
    let Some(fx) = mini_riscv() else { return };
    let b = fx.builder();
    let core = fx.design.resolve("rv_top.u_core").unwrap().hier;
    let mut scenes = vec![b.build_root().unwrap(), b.build_scene(&core).unwrap()];
    let Some(fx) = apb() else { return };
    let b = fx.builder();
    scenes.push(b.build_root().unwrap());
    // a leaf with boundary bundles
    scenes.push(b.build_scene(&fx.all_paths()[2]).unwrap());
    for sc in &scenes {
        let s = &sc.render_scene;
        let what = s.modules[1].name.clone();
        for ppp in [1.0f32, 2.0] {
            let mut cam = Camera::with_pixels_per_point(s, [1600.0 * ppp, 1000.0 * ppp], ppp);
            // everything in view at every zoom of the sweep
            cam.viewport = glam::Vec2::new(9000.0 * ppp, 7000.0 * ppp);
            let mut zoom = 0.08f32;
            let (mut named, mut steps) = (0, 0);
            while zoom < 1.6 {
                cam.zoom = zoom * ppp;
                named += check_names(&what, s, &cam);
                check_labels(&what, s, &cam);
                zoom *= 1.006;
                steps += 1;
            }
            assert!(steps > 450 && named > steps, "{what}: {named} in {steps}");
        }
    }
}

#[test]
fn global_nets_are_tags_not_wires_or_rows() {
    let Some(fx) = mini_riscv() else { return };
    let sc = fx.builder().build_scene(&fx.root()).unwrap();
    let s = &sc.render_scene;
    for t in &s.text_runs {
        assert!(
            t.text != "clk" && t.text != "rst_n",
            "{} drawn as a port row",
            t.text
        );
    }
    assert!(
        s.text_runs
            .iter()
            .any(|t| t.text.starts_with("clk \u{b7} "))
    );
}

#[test]
fn items_keep_their_identity_across_rebuilds_and_dives() {
    let Some(fx) = apb() else { return };
    let b = fx.builder();
    let root = b.build_scene(&fx.root()).unwrap();
    let child = fx.all_paths()[1].clone();
    let sub = b.build_scene(&child).unwrap();
    let (r, c) = (&root.render_scene, &sub.render_scene);
    let key = c.items[c.modules[1].id.0 as usize].key;
    assert_ne!(key, 0);
    assert!(
        r.modules
            .iter()
            .skip(2)
            .any(|m| r.items[m.id.0 as usize].key == key),
        "the child frame is the parent's box"
    );
    let mut cam = Camera::new(r, [1600.0, 1000.0]);
    assert_eq!(cam.transition(r, c), rtlv_render::Transition::Dive);
    while cam.is_animating() {
        cam.update(1.0 / 60.0);
    }
    assert_eq!(cam.transition(c, r), rtlv_render::Transition::Rise);
    // keys are unique, so the swap animation matches items one to one
    let keys: Vec<u64> = r.items.iter().map(|i| i.key).filter(|k| *k != 0).collect();
    assert_eq!(
        keys.iter().collect::<BTreeSet<_>>().len(),
        keys.len(),
        "duplicate keys"
    );
}

// ------------------------------------------------------------------ snapshots

fn save_png(dir: &str, name: &str, w: u32, h: u32, rgba: &[u8]) {
    std::fs::create_dir_all(dir).unwrap();
    let file = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

struct Shot {
    r: Renderer,
    dir: String,
}

impl Shot {
    fn take(&mut self, name: &str, s: &Scene, cam: &Camera, theme: &Theme) {
        let (w, h) = (cam.viewport.x as u32, cam.viewport.y as u32);
        self.r.resize(w, h);
        self.r.render(s, cam, theme).unwrap();
        let img = self.r.read_rgba().unwrap();
        save_png(&self.dir, name, w, h, &img);
    }
}

/// Writes `t9a-*.png`. Skipped unless `RTLV_SNAP_DIR` is set.
#[test]
fn snapshots() {
    let Ok(dir) = std::env::var("RTLV_SNAP_DIR") else {
        return;
    };
    let Ok(mut r) = Renderer::new_headless(1600, 1000, std::env::var("RTLV_GPU").is_err()) else {
        eprintln!("SKIPPED: no adapter");
        return;
    };
    r.set_transitions_enabled(false);
    let mut shot = Shot { r, dir };
    let Some(fx) = mini_riscv() else { return };
    let b = fx.builder();
    let root = b.build_scene(&fx.root()).unwrap();
    let core = b
        .build_scene(&fx.design.resolve("rv_top.u_core").unwrap().hier)
        .unwrap();
    let s = &root.render_scene;
    let fit = Camera::new(s, [1600.0, 1000.0]);
    let ubr = s.modules.iter().find(|m| m.name == "u_bridge").unwrap();
    for theme in [Theme::dark(), Theme::light()] {
        let n = theme.name;
        shot.take(&format!("t9a-root-{n}"), s, &fit, &theme);
        let c = &core.render_scene;
        shot.take(
            &format!("t9a-core-{n}"),
            c,
            &Camera::new(c, [1600.0, 1000.0]),
            &theme,
        );
        let mut near = fit.clone();
        near.zoom = 2.4;
        near.target = glam::Vec2::new(ubr.rect[0] + ubr.rect[2] * 0.5, ubr.rect[1] + 110.0);
        shot.take(&format!("t9a-zoom-{n}"), s, &near, &theme);
        // hover a thick wire, select a box
        let wire = s
            .items
            .iter()
            .position(|i| i.kind == ItemKind::BundleEdge)
            .unwrap();
        shot.r.set_hover(Some(rtlv_render::Id(wire as u32)));
        shot.r.select(Some(ubr.id));
        shot.take(&format!("t9a-states-{n}"), s, &fit, &theme);
        shot.r.set_hover(None);
        shot.r.select(None);
        let trace = root.trace(rtlv_render::Id(wire as u32)).unwrap();
        shot.r.set_highlight(&trace.ids().collect());
        shot.take(&format!("t9a-trace-{n}"), s, &fit, &theme);
        shot.r.set_highlight(&Default::default());
    }
    let theme = Theme::dark();
    let mut far = fit.clone();
    far.zoom = 0.4;
    shot.take("t9a-far-dark", s, &far, &theme);
    // the overview / detail switch, and a dived module at overview zoom
    for (tag, z) in [
        ("52", 0.52f32),
        ("555", 0.555),
        ("57", 0.57),
        ("61", 0.61),
        ("68", 0.68),
    ] {
        let mut c = fit.clone();
        c.zoom = z;
        shot.take(&format!("t9a-lod-{tag}"), s, &c, &theme);
    }
    let c = &core.render_scene;
    let mut over = Camera::new(c, [1600.0, 1000.0]);
    over.zoom = 0.42;
    shot.take("t9a-core-overview-dark", c, &over, &theme);
    for ppp in [1.5f32, 2.0] {
        let mut c = Camera::with_pixels_per_point(s, [800.0 * ppp, 500.0 * ppp], ppp);
        c.zoom = 1.1 * ppp;
        c.target = glam::Vec2::new(ubr.rect[0] + ubr.rect[2] * 0.5, ubr.rect[1] + 90.0);
        shot.take(&format!("t9a-ppp{}", (ppp * 10.0) as u32), s, &c, &theme);
    }
    if let Some(fx) = axi_ahb() {
        let sc = fx.builder().build_scene(&fx.root()).unwrap();
        let s = &sc.render_scene;
        shot.take("t9a-axi-dark", s, &Camera::new(s, [1600.0, 1000.0]), &theme);
    }
    if let Some(fx) = apb() {
        let b = fx.builder();
        let sc = b.build_scene(&fx.root()).unwrap();
        let s = &sc.render_scene;
        let cam = Camera::new(s, [1600.0, 1000.0]);
        shot.take("t9a-apb-light", s, &cam, &Theme::light());
        let id = s
            .items
            .iter()
            .position(|i| i.kind == ItemKind::Bundle && i.name == "u0")
            .unwrap();
        b.toggle(&sc.expand_keys(rtlv_render::Id(id as u32))[0]);
        let open = b.build_scene(&fx.root()).unwrap();
        // mid-way through the expand animation, then the result
        shot.r.set_transitions_enabled(true);
        shot.take("tmp-apb-before", s, &cam, &theme);
        shot.r.set_transition_progress(Some(0.5));
        shot.take("tmp-apb-morph", &open.render_scene, &cam, &theme);
        shot.r.set_transition_progress(Some(1.0));
        let o = &open.render_scene;
        shot.take(
            "t9a-apb-expanded-dark",
            o,
            &Camera::new(o, [1600.0, 1000.0]),
            &theme,
        );
        shot.r.set_transition_progress(None);
        // dive animation, mid flight
        let child = b.build_scene(&fx.all_paths()[2]).unwrap();
        let mut c = Camera::new(o, [1600.0, 1000.0]);
        shot.take("tmp-dive-0", o, &c, &theme);
        c.transition(o, &child.render_scene);
        for _ in 0..11 {
            c.update(1.0 / 60.0);
        }
        shot.take("tmp-dive-mid", &child.render_scene, &c, &theme);
        while c.update(1.0 / 60.0) {}
        shot.take("tmp-dive-end", &child.render_scene, &c, &theme);
        let leaf = b.build_scene(&fx.all_paths()[1]).unwrap();
        let s = &leaf.render_scene;
        shot.take("tmp-leaf", s, &Camera::new(s, [1600.0, 1000.0]), &theme);
    }
}
