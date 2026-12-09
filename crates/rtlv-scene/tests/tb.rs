//! T34: testbench view (ADR-0013, doc 05 "Testbench view"). Trees of the `uvm_apb` fixture are
//! made with the T32 builder (as T33's extraction will fill it) and `resolve_testbench`.
//! Set `RTLV_SNAP_DIR=<dir>` to write the `t34-*.png` snapshots.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use rtlv_db::*;
use rtlv_render::scene::{ItemKind, seg, style};
use rtlv_render::{Camera, Id, Renderer, Scene, Theme, Transition};
use rtlv_scene::{
    SceneOptions, TbScene, TbSceneBuilder, TbTarget, diff_tree, family_paint, tb_kind_index,
};

const ENV: &str = "uvm_test_top.env";
const MASTER: &str = "uvm_test_top.env.master";

fn child<'a>(
    member: &'a str,
    name: NameSpec<'a>,
    class: &'a str,
    condition: CondSpec<'a>,
    loc: Loc,
) -> ChildSpec<'a> {
    ChildSpec {
        member,
        index: None,
        name,
        class,
        condition,
        multiplicity: MultSpec::One,
        loc,
    }
}

fn vif_get(loc: Loc) -> ConfigGetSpec<'static> {
    ConfigGetSpec {
        ctx: ConfigCtx::This,
        path: "",
        field: "vif",
        value_type: "virtual apb_if",
        var: "vif",
        loc,
    }
}

/// The `uvm_apb` fixture (as in the T32 tests) with `slaves` agents in the loop (`None`: the
/// loop bound is not a constant).
fn apb_tb(slaves: Option<u32>) -> TbDb {
    let mut b = TbDbBuilder::new();
    let f = "apb_pkg.sv";
    let l = |b: &mut TbDbBuilder, line| b.loc(f, line, 3);
    let uc = "uvm_component";
    let port = |b: &mut TbDbBuilder, c, n, fam, role, builtin| {
        b.add_port(c, n, fam, role, "apb_item", builtin);
    };

    let loc = l(&mut b, 32);
    let sqr = b.add_class(
        "apb_sequencer",
        "apb_pkg",
        "",
        &["uvm_sequencer#(apb_item)", uc],
        ComponentKind::Sequencer,
        loc,
    );
    port(
        &mut b,
        sqr,
        "seq_item_export",
        PortFamily::SeqItem,
        PortRole::Export,
        true,
    );
    let loc = l(&mut b, 39);
    let drv = b.add_class(
        "apb_driver",
        "apb_pkg",
        "",
        &["uvm_driver#(apb_item)", uc],
        ComponentKind::Driver,
        loc,
    );
    b.set_build_phase(drv, true);
    let loc = l(&mut b, 47);
    b.add_config_get(drv, vif_get(loc));
    port(
        &mut b,
        drv,
        "seq_item_port",
        PortFamily::SeqItem,
        PortRole::Port,
        true,
    );
    let loc = l(&mut b, 68);
    let err = b.add_class(
        "apb_err_driver",
        "apb_pkg",
        "",
        &["apb_driver", "uvm_driver#(apb_item)", uc],
        ComponentKind::Driver,
        loc,
    );
    port(
        &mut b,
        err,
        "seq_item_port",
        PortFamily::SeqItem,
        PortRole::Port,
        true,
    );
    let loc = l(&mut b, 75);
    let mon = b.add_class(
        "apb_monitor",
        "apb_pkg",
        "",
        &["uvm_monitor", uc],
        ComponentKind::Monitor,
        loc,
    );
    b.set_build_phase(mon, true);
    port(
        &mut b,
        mon,
        "ap",
        PortFamily::Analysis,
        PortRole::Port,
        false,
    );
    let loc = l(&mut b, 85);
    b.add_config_get(mon, vif_get(loc));

    let loc = l(&mut b, 102);
    let agent = b.add_class(
        "apb_agent",
        "apb_pkg",
        "",
        &["uvm_agent", uc],
        ComponentKind::Agent,
        loc,
    );
    b.set_build_phase(agent, true)
        .set_connect_phase(agent, false);
    for (line, m, class, cond) in [
        (112, "mon", "apb_monitor", CondSpec::None),
        (114, "sqr", "apb_sequencer", CondSpec::ActiveOnly),
        (115, "drv", "apb_driver", CondSpec::ActiveOnly),
    ] {
        let loc = l(&mut b, line);
        b.add_child(agent, child(m, NameSpec::Literal(m), class, cond, loc));
    }
    let loc = l(&mut b, 120);
    b.add_connection(
        agent,
        "drv.seq_item_port",
        "sqr.seq_item_export",
        CondSpec::ActiveOnly,
        MultSpec::One,
        loc,
    );

    let loc = l(&mut b, 124);
    let sb = b.add_class(
        "apb_scoreboard",
        "apb_pkg",
        "",
        &["uvm_scoreboard", uc],
        ComponentKind::Scoreboard,
        loc,
    );
    b.set_build_phase(sb, false);
    port(
        &mut b,
        sb,
        "item_imp",
        PortFamily::Analysis,
        PortRole::Imp,
        false,
    );

    let loc = l(&mut b, 138);
    let env = b.add_class(
        "apb_env",
        "apb_pkg",
        "",
        &["uvm_env", uc],
        ComponentKind::Env,
        loc,
    );
    b.set_build_phase(env, true).set_connect_phase(env, false);
    let loc = l(&mut b, 150);
    b.add_child(
        env,
        child(
            "master",
            NameSpec::Literal("master"),
            "apb_agent",
            CondSpec::None,
            loc,
        ),
    );
    let loc = l(&mut b, 151);
    b.add_config_set(
        env,
        ConfigSetSpec {
            ctx: ConfigCtx::This,
            path: NameSpec::Literal("snoop"),
            field: "is_active",
            value: "UVM_PASSIVE",
            value_type: "uvm_active_passive_enum",
            condition: CondSpec::None,
            loc,
        },
    );
    let loc = l(&mut b, 152);
    b.add_child(
        env,
        child(
            "snoop",
            NameSpec::Literal("snoop"),
            "apb_agent",
            CondSpec::None,
            loc,
        ),
    );
    let loc = l(&mut b, 154);
    b.add_child(
        env,
        ChildSpec {
            member: "slaves",
            index: Some("i"),
            name: NameSpec::Format {
                template: "slave_%0d",
                var: "i",
            },
            class: "apb_agent",
            condition: CondSpec::None,
            multiplicity: MultSpec::Loop {
                count: slaves,
                var: "i",
            },
            loc,
        },
    );
    let loc = l(&mut b, 155);
    b.add_child(
        env,
        child(
            "sb",
            NameSpec::Literal("sb"),
            "apb_scoreboard",
            CondSpec::None,
            loc,
        ),
    );
    for (line, from) in [(158, "master.mon.ap"), (159, "snoop.mon.ap")] {
        let loc = l(&mut b, line);
        b.add_connection(env, from, "sb.item_imp", CondSpec::None, MultSpec::One, loc);
    }

    let loc = l(&mut b, 163);
    let base = b.add_class(
        "base_test",
        "apb_pkg",
        "",
        &["uvm_test", uc],
        ComponentKind::Test,
        loc,
    );
    b.set_build_phase(base, true);
    let loc = l(&mut b, 171);
    b.add_child(
        base,
        child(
            "env",
            NameSpec::Literal("env"),
            "apb_env",
            CondSpec::None,
            loc,
        ),
    );
    let loc = l(&mut b, 185);
    let ovr = b.add_class(
        "override_test",
        "apb_pkg",
        "",
        &["base_test", "uvm_test", uc],
        ComponentKind::Test,
        loc,
    );
    b.set_build_phase(ovr, true);
    let loc = l(&mut b, 191);
    b.add_type_override(ovr, "apb_driver", "apb_err_driver", loc);
    let loc = b.loc("tb_top.sv", 12, 5);
    b.add_module_config_set(
        "tb_top",
        ConfigSetSpec {
            ctx: ConfigCtx::Absolute,
            path: NameSpec::Literal("uvm_test_top.env.*"),
            field: "vif",
            value: "tb_top.bus",
            value_type: "virtual apb_if",
            condition: CondSpec::None,
            loc,
        },
    );
    b.build()
}

fn tree(test: &str, slaves: Option<u32>) -> Arc<ComponentTree> {
    Arc::new(resolve_testbench(&apb_tb(slaves), test).unwrap())
}

fn builder(t: &Arc<ComponentTree>) -> TbSceneBuilder {
    TbSceneBuilder::new(t.clone(), &SceneOptions::default())
}

fn box_rect(s: &TbScene, path: &str) -> [f32; 4] {
    let id = s
        .component_id(path)
        .unwrap_or_else(|| panic!("no box {path}"));
    let m = s.render_scene.module_of(id).unwrap();
    s.render_scene.modules[m].rect
}

/// Centre of the pin dot of `id`.
fn pin_xy(s: &Scene, id: Id) -> [f32; 2] {
    let r = s
        .rects
        .iter()
        .find(|r| r.id == id.0 && r.style == style::PORT)
        .unwrap();
    [r.rect[0] + r.rect[2] * 0.5, r.rect[1] + r.rect[3] * 0.5]
}

fn r(v: f32) -> i32 {
    v.round() as i32
}

/// Placement dump: frame, boxes with their pins, tags, wires.
fn placement(s: &TbScene) -> String {
    let sc = &s.render_scene;
    let mut o = format!("focus {}\n", s.path);
    let f = sc.modules[1].rect;
    o += &format!("frame {}x{}\n", r(f[2]), r(f[3]));
    let mut pins: Vec<(String, String)> = Vec::new();
    for (i, _) in sc.items.iter().enumerate().skip(1) {
        let id = Id(i as u32);
        match s.target(id) {
            Some(TbTarget::Pin {
                component, label, ..
            }) => {
                let [x, y] = pin_xy(sc, id);
                let name = component.rsplit('.').next().unwrap().to_string();
                pins.push((name, format!("pin {label} @{},{}", r(x), r(y))));
            }
            Some(TbTarget::Tag { label, input, .. }) => {
                let rc = sc
                    .rects
                    .iter()
                    .find(|q| q.id == id.0 && q.style == style::TAG);
                let rc = rc.unwrap().rect;
                o += &format!(
                    "tag {} {label} [{} {} {} {}]\n",
                    if *input { "in " } else { "out" },
                    r(rc[0]),
                    r(rc[1]),
                    r(rc[2]),
                    r(rc[3])
                );
            }
            _ => {}
        }
    }
    for m in sc.modules.iter().skip(2) {
        let [x, y, w, h] = m.rect;
        o += &format!("box {} [{} {} {} {}]\n", m.name, r(x), r(y), r(w), r(h));
        for (_, p) in pins.iter().filter(|p| p.0 == m.name) {
            o += &format!("  {p}\n");
        }
    }
    for (i, w) in s.wires().iter().enumerate() {
        let pts = &s
            .placed
            .edges
            .iter()
            .find(|e| e.id == i as u32)
            .unwrap()
            .points;
        let pts: Vec<String> = pts
            .iter()
            .map(|p| format!("{},{}", r(p.0), r(p.1)))
            .collect();
        o += &format!(
            "wire {} -> {} {:?} x{}{} [{}]\n",
            w.src,
            w.dst,
            w.family,
            w.edges.len(),
            if w.lifted { " lifted" } else { "" },
            pts.join(" ")
        );
    }
    o
}

#[test]
fn golden_placement_env_and_agent() {
    let t = tree("base_test", Some(2));
    let b = builder(&t);
    let env = b.build_scene(ENV).unwrap();
    insta::assert_snapshot!("t34_env", placement(&env));
    let master = b.build_scene(MASTER).unwrap();
    insta::assert_snapshot!("t34_master", placement(&master));
    // deterministic: a second builder gives the same drawing
    let again = builder(&t).build_scene(ENV).unwrap();
    assert_eq!(placement(&again), placement(&env));
    // the root shows the env alone; everything else is inside it
    let root = b.build_root().unwrap();
    assert_eq!(root.path, "uvm_test_top");
    assert_eq!(root.box_ids().len(), 1);
    assert!(root.wires().is_empty());
    assert!(b.build_scene("uvm_test_top.nope").is_err());
}

#[test]
fn data_flows_left_to_right() {
    let t = tree("base_test", Some(2));
    let b = builder(&t);
    let env = b.build_scene(ENV).unwrap();
    let right = |r: [f32; 4]| r[0] + r[2];
    let sb = box_rect(&env, "uvm_test_top.env.sb");
    for a in ["master", "snoop"] {
        let m = box_rect(&env, &format!("{ENV}.{a}"));
        assert!(right(m) < sb[0], "{a} (monitor side) before the scoreboard");
    }
    let m = b.build_scene(MASTER).unwrap();
    let sqr = box_rect(&m, "uvm_test_top.env.master.sqr");
    let drv = box_rect(&m, "uvm_test_top.env.master.drv");
    let mon = box_rect(&m, "uvm_test_top.env.master.mon");
    assert!(right(sqr) < drv[0], "sequencer before driver");
    // the monitor feeds the scoreboard outside: a tag on the right
    let tag = m
        .render_scene
        .rects
        .iter()
        .find(|q| q.style == style::TAG)
        .unwrap()
        .rect;
    assert!(right(mon) < tag[0]);
    // every wire runs from an output pin on the right of its box to an input on the left
    for s in [&env, &m] {
        for (i, w) in s.wires().iter().enumerate() {
            let pts = &s
                .placed
                .edges
                .iter()
                .find(|e| e.id == i as u32)
                .unwrap()
                .points;
            let (a, z) = (pts[0], *pts.last().unwrap());
            assert!(a.0 < z.0, "{} -> {} runs left to right", w.src, w.dst);
        }
    }
    let seq: Vec<_> = m.wires().into_iter().map(|w| (w.src, w.dst)).collect();
    assert!(seq.contains(&("sqr:seq_item_export".into(), "drv:seq_item_port".into())));
    assert!(seq.contains(&("mon:ap".into(), "<out>:sb.item_imp".into())));
}

#[test]
fn deeper_connections_are_lifted_to_the_child_boxes() {
    let t = tree("base_test", Some(2));
    let b = builder(&t);
    let env = b.build_scene(ENV).unwrap();
    let w = env.wires();
    assert_eq!(w.len(), 2, "{w:?}");
    assert_eq!(w.iter().filter(|w| w.lifted).count(), 2);
    let ends: BTreeSet<_> = w.iter().map(|w| (w.src.as_str(), w.dst.as_str())).collect();
    assert_eq!(
        ends,
        [
            ("master:mon.ap", "sb:item_imp"),
            ("snoop:mon.ap", "sb:item_imp")
        ]
        .into_iter()
        .collect()
    );
    // one pin on the scoreboard takes both wires
    let pins: Vec<_> = (1..env.render_scene.items.len())
        .filter_map(|i| match env.target(Id(i as u32)) {
            Some(TbTarget::Pin {
                component,
                label,
                ports,
            }) => Some((component.clone(), label.clone(), ports.clone())),
            _ => None,
        })
        .collect();
    let sb: Vec<_> = pins.iter().filter(|p| p.0.ends_with(".sb")).collect();
    assert_eq!(sb.len(), 1);
    assert_eq!(sb[0].2, vec!["uvm_test_top.env.sb.item_imp".to_string()]);
    let lifted = pins.iter().find(|p| p.0 == MASTER).unwrap();
    assert_eq!(lifted.1, "mon.ap");
    assert_eq!(lifted.2, vec!["uvm_test_top.env.master.mon.ap".to_string()]);
    // unconnected slave monitors: nothing lifted onto the slave boxes
    assert!(!pins.iter().any(|p| p.0.contains("slave")));
    // inside the agent, the same connection is the monitor's own port, not lifted
    let m = b.build_scene(MASTER).unwrap();
    assert_eq!(m.wires().iter().filter(|w| w.lifted).count(), 0);
    assert_eq!(m.wires().len(), 2);
    // wires carry the family colour
    let wire = env
        .render_scene
        .edges
        .iter()
        .find(|e| matches!(env.target(Id(e.id)), Some(TbTarget::Wire { .. })))
        .unwrap();
    assert_eq!(wire.accent as u32, family_paint(PortFamily::Analysis));
    // passive snoop has no driver / sequencer
    let snoop = b.build_scene("uvm_test_top.env.snoop").unwrap();
    assert_eq!(snoop.box_ids().len(), 1);
}

/// The env of `base_test` with one component in every state (overlay and resolver states set
/// by hand) plus an unknown-count loop `slave[*]`.
fn status_tree() -> Arc<ComponentTree> {
    let mut t = (*tree("base_test", Some(2))).clone();
    let idx = |t: &ComponentTree, p: &str| t.node_index(&format!("{ENV}.{p}")).unwrap();
    let s0 = idx(&t, "slave_0");
    t.nodes[s0].status = NodeStatus::Conditional("only if cfg.has_slave".into());
    let s1 = idx(&t, "slave_1");
    t.nodes[s1].presence = Some(Presence::StaticOnly);
    let sn = idx(&t, "snoop");
    t.nodes[sn].presence = Some(Presence::RuntimeOnly);
    let sb = idx(&t, "sb");
    t.nodes[sb].status = NodeStatus::Unknown("get_name()".into());
    let m = idx(&t, "master");
    t.nodes[m].runtime_class = Some("apb_master_agent".into());
    let mut stack = t.nodes[s0].clone();
    stack.name = "slave[*]".into();
    stack.path = format!("{ENV}.slave[*]");
    stack.status = NodeStatus::Certain;
    stack.unknown_count = true;
    t.nodes.push(stack);
    for e in &mut t.edges {
        if e.port.contains("snoop") {
            e.presence = Some(Presence::RuntimeOnly);
        } else if e.port.contains("master.mon") {
            e.status = NodeStatus::Conditional("cfg.checks".into());
        }
    }
    Arc::new(t)
}

fn card_styles(s: &TbScene, path: &str) -> Vec<u32> {
    let id = s.component_id(path).unwrap();
    s.render_scene
        .rects
        .iter()
        .filter(|r| r.id == id.0 && r.kind == 0.0 && r.style != style::CHIP)
        .map(|r| r.style)
        .collect()
}

#[test]
fn status_styles() {
    let t = status_tree();
    let s = builder(&t).build_scene(ENV).unwrap();
    let p = |n: &str| format!("{ENV}.{n}");
    assert_eq!(card_styles(&s, &p("master")), vec![style::CARD]);
    assert_eq!(card_styles(&s, &p("slave_0")), vec![style::DASHED]);
    assert_eq!(card_styles(&s, &p("slave_1")), vec![style::GHOST]);
    assert_eq!(card_styles(&s, &p("snoop")), vec![style::DOTTED]);
    assert_eq!(card_styles(&s, &p("slave[*]")), vec![style::CARD; 3]);
    let texts = |path: &str| -> Vec<(String, bool)> {
        let id = s.component_id(path).unwrap().0;
        s.render_scene
            .text_runs
            .iter()
            .filter(|t| t.id == id)
            .map(|t| (t.text.clone(), t.italic))
            .collect()
    };
    assert!(
        texts(&p("sb")).contains(&("sb".into(), true)),
        "unknown: italic"
    );
    assert!(texts(&p("master")).contains(&("master".into(), false)));
    assert!(texts(&p("snoop")).iter().any(|t| t.0 == "sim"));
    assert!(
        texts(&p("master"))
            .iter()
            .any(|t| t.0 == "sim: apb_master_agent"),
        "class chip"
    );
    assert!(texts(&p("slave[*]")).iter().any(|t| t.0 == "slave[*]"));
    // kind badge and accent
    assert!(texts(&p("sb")).iter().any(|t| t.0 == "SB"));
    let card = s
        .render_scene
        .rects
        .iter()
        .find(|r| r.id == s.component_id(&p("sb")).unwrap().0 && r.style == style::CARD)
        .unwrap();
    assert_eq!(
        card.accent as u32,
        rtlv_render::scene::paint::tb_kind(tb_kind_index(ComponentKind::Scoreboard))
    );
    // wire patterns: conditional dashed, run-time only dotted
    let pattern = |src: &str| {
        let i = s
            .wires()
            .iter()
            .position(|w| w.src.starts_with(src))
            .unwrap();
        let id = s
            .render_scene
            .items
            .iter()
            .enumerate()
            .find(|(k, it)| {
                it.kind == ItemKind::Edge
                    && matches!(s.target(Id(*k as u32)), Some(TbTarget::Wire { edges }) if *edges == s.wires()[i].edges)
            })
            .unwrap()
            .0;
        s.render_scene
            .edges
            .iter()
            .find(|e| e.id == id as u32)
            .unwrap()
            .shape
            & !seg::MASK
    };
    assert_eq!(pattern("master"), seg::DASHED);
    assert_eq!(pattern("snoop"), seg::DOTTED);
    // hover texts
    let hover = |n: &str| s.hover_text(s.component_id(&p(n)).unwrap());
    // condition texts are complete phrases (ADR-0013, ratified after T38): shown as is
    assert_eq!(hover("slave_0").as_deref(), Some("only if cfg.has_slave"));
    assert_eq!(
        hover("slave_1").as_deref(),
        Some("not created in the simulated run")
    );
    assert_eq!(hover("snoop").as_deref(), Some("only in the simulator run"));
}

#[test]
fn unknown_loop_count_is_one_stacked_box() {
    let t = tree("base_test", None);
    let s = builder(&t).build_scene(ENV).unwrap();
    // the template `slave_%0d` keeps its literal part (ADR-0013, amended after T37)
    let stack = format!("{ENV}.slave_[*]");
    assert_eq!(card_styles(&s, &stack).len(), 3, "card + two sheets");
    // its loop text is a complete phrase, shown as is
    let hover = s.hover_text(s.component_id(&stack).unwrap()).unwrap();
    assert!(hover.starts_with("loop over "), "{hover}");
    assert!(!hover.contains("if loop"), "{hover}");
    assert!(s.component_id(&format!("{ENV}.slave_0")).is_none());
}

fn headless() -> Option<Renderer> {
    match Renderer::new_headless(1400, 900, std::env::var("RTLV_GPU").is_err()) {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("SKIPPED: no wgpu adapter ({e})");
            None
        }
    }
}

fn save_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let Ok(dir) = std::env::var("RTLV_SNAP_DIR") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn distinct(rgba: &[u8], bg: [f32; 4]) -> usize {
    let bg = bg.map(|c| (c * 255.0).round() as i32);
    rgba.chunks_exact(4)
        .filter(|p| (0..3).any(|i| (p[i] as i32 - bg[i]).abs() > 6))
        .count()
}

#[test]
fn status_styles_snapshot_in_both_themes() {
    let Some(mut r) = headless() else { return };
    r.set_transitions_enabled(false);
    let plain = tree("override_test", Some(2));
    let st = status_tree();
    let shots: Vec<(&str, TbScene)> = vec![
        ("env", builder(&plain).build_scene(ENV).unwrap()),
        ("agent", builder(&plain).build_scene(MASTER).unwrap()),
        ("status", builder(&st).build_scene(ENV).unwrap()),
    ];
    for theme in [Theme::dark(), Theme::light()] {
        for (name, s) in &shots {
            let sc = &s.render_scene;
            let cam = Camera::new(sc, [1400.0, 900.0]);
            r.render(sc, &cam, &theme).unwrap();
            let img = r.read_rgba().unwrap();
            let n = distinct(&img, theme.bg);
            assert!(n > 20_000, "{name} {}: {n} pixels drawn", theme.name);
            save_png(&format!("t34-{name}-{}", theme.name), 1400, 900, &img);
        }
    }
}

#[test]
fn change_set_marks_an_added_agent() {
    let old = tree("base_test", Some(2));
    let new = tree("base_test", Some(3));
    let ch = diff_tree(&old, &new);
    let s2 = format!("{ENV}.slave_2");
    assert!(ch.components.added.contains(&s2));
    assert_eq!(ch.components.added.len(), 4, "agent, drv, mon, sqr");
    assert!(ch.components.removed.is_empty() && ch.components.changed.is_empty());
    assert!(ch.connections.added.contains(&(
        format!("{s2}.drv.seq_item_port"),
        format!("{s2}.sqr.seq_item_export")
    )));
    assert!(diff_tree(&new, &new).is_empty());

    // keep the order of the scene shown before
    let ob = builder(&old);
    let before = ob.build_scene(ENV).unwrap();
    let nb = builder(&new);
    nb.set_hints(ob.hints());
    let after = nb.build_scene(ENV).unwrap();
    let m = after.mark_changes(&ch).unwrap();
    let id = after.component_id(&s2).unwrap();
    assert_eq!(m.added, vec![id]);
    assert!(m.changed.is_empty());
    let b = m.bounds.unwrap();
    let rc = box_rect(&after, &s2);
    assert!(b[0] <= rc[0] && b[1] <= rc[1] && b[0] + b[2] >= rc[0] + rc[2]);
    assert_eq!(m.added_counts.instances, 4);
    assert!(!m.mostly_new);
    // boxes that were there keep their column order
    let col = |s: &TbScene, n: &str| box_rect(s, &format!("{ENV}.{n}"))[0];
    for n in ["master", "snoop", "sb", "slave_0", "slave_1"] {
        assert_eq!(
            col(&before, "sb") > col(&before, n),
            col(&after, "sb") > col(&after, n),
            "{n}"
        );
    }
    // nothing changed inside the master agent: no marker there; the new agent is all new
    assert!(nb.build_scene(MASTER).unwrap().mark_changes(&ch).is_none());
    let inner = nb.build_scene(&s2).unwrap().mark_changes(&ch).unwrap();
    assert!(inner.mostly_new);
    // same scene, same keys: the swap animation matches survivors
    let keys = |s: &TbScene| -> HashSet<u64> {
        s.render_scene
            .items
            .iter()
            .map(|i| i.key)
            .filter(|k| *k != 0)
            .collect()
    };
    let (k0, k1) = (keys(&before), keys(&after));
    assert!(k0.is_subset(&k1));
    assert_eq!(k1.len() - k0.len(), 1, "only the new box");
}

#[test]
fn navigation_keys_follow_component_paths() {
    let t = tree("base_test", Some(2));
    let b = builder(&t);
    let env = b.build_scene(ENV).unwrap();
    let master = b.build_scene(MASTER).unwrap();
    let id = env.component_id(MASTER).unwrap();
    assert_eq!(env.component_of(id), Some(MASTER));
    let (a, z) = (&env.render_scene, &master.render_scene);
    assert_eq!(a.key_of(id.0), z.key_of(z.modules[1].id.0));
    let mut cam = Camera::new(a, [1400.0, 900.0]);
    assert_eq!(cam.transition(a, z), Transition::Dive);
    while cam.is_animating() {
        cam.update(1.0 / 60.0);
    }
    assert_eq!(cam.transition(z, a), Transition::Rise);
    let keys: Vec<u64> = a.items.iter().map(|i| i.key).filter(|k| *k != 0).collect();
    assert_eq!(keys.iter().collect::<BTreeSet<_>>().len(), keys.len());
    // layout cache and search
    assert_eq!(b.search("sb", 5), vec![format!("{ENV}.sb")]);
    assert_eq!(b.search("slave", 9).len(), 8);
}

/// T35: moved blocks in the testbench view (doc 06): a dragged box or tag keeps its position,
/// the others stay, wires stay attached and orthogonal, the frame grows to hold it, and the
/// builder applies an arrangement keyed by the focus component's path.
#[test]
fn moved_boxes_and_tags_keep_position_and_wires_stay_attached() {
    let t = tree("base_test", Some(2));
    let b = builder(&t);
    let s = b.build_scene(ENV).unwrap();
    assert!(!s.render_scene.live);
    let keys: Vec<&str> = s.movable().iter().map(|m| m.0.as_str()).collect();
    for k in ["master", "sb", "slave_0", "snoop"] {
        assert!(keys.contains(&k), "{keys:?}");
    }
    let sb = s.component_id("uvm_test_top.env.sb").unwrap();
    assert_eq!(s.drag_key(sb), Some("sb"));
    // a pin drags its box
    let pin = (1..s.render_scene.items.len() as u32)
        .map(Id)
        .find(|id| matches!(s.target(*id), Some(TbTarget::Pin { component, .. }) if component.ends_with(".sb")))
        .unwrap();
    assert_eq!(s.drag_key(pin), Some("sb"));
    let before = s.item_rect("sb").unwrap();
    let master = s.item_rect("master").unwrap();
    let to = [before[0] + 40.0, before[1] + 900.0];
    let m = s.moved("sb", to);
    assert!(m.render_scene.live);
    assert_eq!(m.item_rect("sb").unwrap()[..2], to);
    assert_eq!(box_rect(&m, "uvm_test_top.env.sb")[..2], to);
    assert_eq!(m.item_rect("master").unwrap(), master, "the others stay");
    let frame = m.render_scene.modules[1].rect;
    assert!(frame[1] + frame[3] >= to[1] + before[3], "{frame:?}");
    // wires: orthogonal, and each ends on a pin dot
    let dots: Vec<[f32; 2]> = m.placed.ports.iter().map(|p| [p.x, p.y]).collect();
    assert!(!m.placed.edges.is_empty());
    for e in &m.placed.edges {
        for w in e.points.windows(2) {
            let (a, c) = (w[0], w[1]);
            assert!(
                (a.0 - c.0).abs() < 0.01 || (a.1 - c.1).abs() < 0.01,
                "diagonal {a:?} {c:?}"
            );
        }
        for end in [e.points[0], *e.points.last().unwrap()] {
            assert!(
                dots.iter()
                    .any(|d| (d[0] - end.0).abs() < 0.5 && (d[1] - end.1).abs() < 0.5),
                "loose end {end:?}"
            );
        }
    }
    // a boundary tag moves too
    let ms = b.build_scene(MASTER).unwrap();
    let tag = ms
        .movable()
        .iter()
        .find(|m| m.0.starts_with('<'))
        .map(|m| (m.0.clone(), m.2))
        .expect("a tag in the agent view");
    let moved_tag = ms.moved(&tag.0, [tag.1[0], tag.1[1] + 120.0]);
    assert_eq!(moved_tag.item_rect(&tag.0).unwrap()[1], tag.1[1] + 120.0);
    // the builder applies an arrangement keyed by component path, to that component only
    let mut a = rtlv_scene::Arrangement::default();
    a.set(ENV, "sb", to);
    b.set_arrangement(a.clone());
    assert_eq!(b.arrangement(), a);
    let again = b.build_scene(ENV).unwrap();
    assert_eq!(again.item_rect("sb").unwrap()[..2], to);
    assert_eq!(again.positions().get("sb"), Some(&to));
    assert!(!again.render_scene.live);
    assert_eq!(
        b.build_scene(MASTER).unwrap().item_rect(&tag.0),
        Some(tag.1)
    );
    // unknown keys and non-finite positions are ignored
    let same = s.moved("nothing", [1.0, 2.0]);
    assert_eq!(same.item_rect("sb"), Some(before));
    let same = s.moved("sb", [f32::NAN, 0.0]);
    assert_eq!(same.item_rect("sb"), Some(before));
}

/// T40 (T37 finding 4): a port of the focus component connected to a child is one boundary tag
/// wired to the child pin, also when the port is connected outside too and when the wire's data
/// flow puts the tag on the other side than the port's own role would (a get port fed by a
/// child fifo).
#[test]
fn focus_port_connected_to_a_child_is_one_wired_tag() {
    let mut t = (*tree("base_test", Some(2))).clone();
    let sb_path = format!("{ENV}.sb");
    let sb = t.node_index(&sb_path).unwrap();
    let port = |name: &str, family, role| TreePort {
        name: name.into(),
        family,
        role,
        item_type: "apb_item".into(),
        builtin: false,
        presence: None,
    };
    t.nodes[sb]
        .ports
        .push(port("err_get", PortFamily::Get, PortRole::Port));
    t.nodes[sb]
        .ports
        .push(port("fwd_ap", PortFamily::Analysis, PortRole::Port));
    let mut fifo = t.nodes[sb].clone();
    fifo.name = "err_fifo".into();
    fifo.path = format!("{sb_path}.err_fifo");
    fifo.parent = Some(sb);
    fifo.kind = ComponentKind::Fifo;
    fifo.class = "uvm_tlm_analysis_fifo".into();
    fifo.declared_class = fifo.class.clone();
    fifo.ports = vec![
        port("blocking_get_export", PortFamily::Get, PortRole::Export),
        port("put_ap", PortFamily::Analysis, PortRole::Port),
    ];
    t.nodes.push(fifo);
    let edge = |p: &str, q: &str, family, flow| TreeEdge {
        port: p.into(),
        provider: q.into(),
        port_node: None,
        provider_node: None,
        family,
        flow,
        status: NodeStatus::Certain,
        loc: None,
        presence: None,
    };
    let get = PortFamily::Get;
    let ana = PortFamily::Analysis;
    t.edges.extend([
        // inside: sb.err_get <- err_fifo (reverse flow), sb.fwd_ap <- err_fifo.put_ap
        edge(
            &format!("{sb_path}.err_get"),
            &format!("{sb_path}.err_fifo.blocking_get_export"),
            get,
            Flow::Reverse,
        ),
        edge(
            &format!("{sb_path}.err_fifo.put_ap"),
            &format!("{sb_path}.fwd_ap"),
            ana,
            Flow::Forward,
        ),
        // and outside
        edge(
            &format!("{sb_path}.fwd_ap"),
            &format!("{ENV}.master.mon.item_imp"),
            ana,
            Flow::Forward,
        ),
    ]);
    let t = Arc::new(t);
    let s = builder(&t).build_scene(&sb_path).unwrap();
    let tags = |label: &str| -> Vec<bool> {
        (1..)
            .map(Id)
            .map_while(|id| s.target(id))
            .filter_map(|x| match x {
                TbTarget::Tag {
                    label: l, input, ..
                } if l == label => Some(*input),
                _ => None,
            })
            .collect()
    };
    // one tag each, on the side of the wire's data flow (both feed the focus from inside)
    assert_eq!(tags("err_get"), vec![false]);
    assert_eq!(tags("fwd_ap"), vec![false]);
    let wires: Vec<_> = s.wires().into_iter().map(|w| (w.src, w.dst)).collect();
    assert!(wires.contains(&(
        "err_fifo:blocking_get_export".into(),
        "<out>:err_get".into()
    )));
    assert!(wires.contains(&("err_fifo:put_ap".into(), "<out>:fwd_ap".into())));
    assert_eq!(wires.len(), 2, "the outside connection is not drawn here");
}

fn tport(name: &str, family: PortFamily, role: PortRole) -> TreePort {
    TreePort {
        name: name.into(),
        family,
        role,
        item_type: "apb_item".into(),
        builtin: false,
        presence: None,
    }
}

fn tedge(p: &str, q: &str, family: PortFamily, flow: Flow) -> TreeEdge {
    TreeEdge {
        port: p.into(),
        provider: q.into(),
        port_node: None,
        provider_node: None,
        family,
        flow,
        status: NodeStatus::Certain,
        loc: None,
        presence: None,
    }
}

/// T40b: the focus's own `ap` and the parent's own `ap` (a connection leaving the focus) are two
/// tags with distinct keys, each wired to its own child pin, and the keys are stable.
#[test]
fn own_port_tag_and_outside_tag_with_equal_labels_stay_apart() {
    let mut t = (*tree("base_test", Some(2))).clone();
    let sb_path = format!("{ENV}.sb");
    let sb = t.node_index(&sb_path).unwrap();
    let env = t.node_index(ENV).unwrap();
    let ana = PortFamily::Analysis;
    t.nodes[sb].ports.push(tport("ap", ana, PortRole::Port));
    t.nodes[env].ports.push(tport("ap", ana, PortRole::Port));
    let mut fifo = t.nodes[sb].clone();
    fifo.name = "fifo".into();
    fifo.path = format!("{sb_path}.fifo");
    fifo.parent = Some(sb);
    fifo.kind = ComponentKind::Fifo;
    fifo.ports = vec![
        tport("put_ap", ana, PortRole::Port),
        tport("up_ap", ana, PortRole::Port),
    ];
    t.nodes.push(fifo);
    t.edges.extend([
        // sb.fifo.put_ap -> sb.ap (own port of the focus)
        tedge(
            &format!("{sb_path}.fifo.put_ap"),
            &format!("{sb_path}.ap"),
            ana,
            Flow::Forward,
        ),
        // sb.fifo.up_ap -> env.ap (the parent's own port: label `ap` seen from sb)
        tedge(
            &format!("{sb_path}.fifo.up_ap"),
            &format!("{ENV}.ap"),
            ana,
            Flow::Forward,
        ),
    ]);
    let t = Arc::new(t);
    let s = builder(&t).build_scene(&sb_path).unwrap();
    let tags: Vec<(Id, Vec<String>)> = (1..)
        .map(Id)
        .map_while(|id| s.target(id).map(|x| (id, x)))
        .filter_map(|(id, x)| match x {
            TbTarget::Tag { label, ports, .. } if label == "ap" => Some((id, ports.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(tags.len(), 2, "two `ap` tags drawn: {tags:?}");
    let ports: BTreeSet<Vec<String>> = tags.iter().map(|t| t.1.clone()).collect();
    assert!(ports.contains(&vec![format!("{sb_path}.ap")]), "{ports:?}");
    assert!(ports.contains(&vec![format!("{ENV}.ap")]), "{ports:?}");
    let sc = &s.render_scene;
    assert_ne!(sc.key_of(tags[0].0.0), sc.key_of(tags[1].0.0));
    let wires: BTreeSet<(String, String)> = s.wires().into_iter().map(|w| (w.src, w.dst)).collect();
    assert!(
        wires.contains(&("fifo:put_ap".into(), "<out>:ap".into())),
        "{wires:?}"
    );
    assert!(
        wires.contains(&("fifo:up_ap".into(), "<out>:^ap".into())),
        "{wires:?}"
    );
    assert_eq!(wires.len(), 2);
    let keys: Vec<u64> = sc.items.iter().map(|i| i.key).filter(|k| *k != 0).collect();
    assert_eq!(keys.iter().collect::<BTreeSet<_>>().len(), keys.len());
    // stable across rebuilds (fresh builder): same item keys, same movable keys
    let s2 = builder(&t).build_scene(&sb_path).unwrap();
    let keys2: Vec<u64> = s2
        .render_scene
        .items
        .iter()
        .map(|i| i.key)
        .filter(|k| *k != 0)
        .collect();
    assert_eq!(keys, keys2);
    let mk = |s: &TbScene| s.movable().iter().map(|m| m.0.clone()).collect::<Vec<_>>();
    assert_eq!(mk(&s), mk(&s2));
    assert!(mk(&s).contains(&"<out>:ap".to_string()) && mk(&s).contains(&"<out>:^ap".to_string()));
    // a new connection to the parent's `ap` marks that tag's wire, never the focus's own `ap`
    let own = tags
        .iter()
        .find(|x| x.1 == vec![format!("{sb_path}.ap")])
        .map(|x| sc.key_of(x.0.0))
        .unwrap();
    let mut t3 = (*t).clone();
    t3.edges.push(tedge(
        &format!("{sb_path}.fifo.put_ap"),
        &format!("{ENV}.ap"),
        ana,
        Flow::Forward,
    ));
    let t3 = Arc::new(t3);
    let s3 = builder(&t3).build_scene(&sb_path).unwrap();
    let ch = s3
        .mark_changes(&diff_tree(&t, &t3))
        .expect("a change is marked");
    let marked: Vec<u64> = ch
        .added
        .iter()
        .chain(&ch.changed)
        .map(|id| s3.render_scene.key_of(id.0))
        .collect();
    assert!(!ch.added.is_empty(), "{ch:?}");
    assert!(!marked.contains(&own), "own `ap` tag marked: {ch:?}");
}

/// T40b: children are laid out in natural name order (`agt_2` before `agt_10`) whatever the
/// tree order, and pin rows sort the same way.
#[test]
fn children_and_pins_in_natural_order() {
    let mut t = (*tree("base_test", Some(2))).clone();
    let env = t.node_index(ENV).unwrap();
    let mut pool = t.nodes[env].clone();
    pool.name = "pool".into();
    pool.path = format!("{ENV}.pool");
    pool.parent = Some(env);
    pool.ports.clear();
    let pi = t.nodes.len();
    t.nodes.push(pool);
    for name in ["agt_10", "agt_2", "agt_1"] {
        let mut a = t.nodes[pi].clone();
        a.name = name.into();
        a.path = format!("{ENV}.pool.{name}");
        a.parent = Some(pi);
        a.kind = ComponentKind::Agent;
        if name == "agt_1" {
            a.ports = vec![
                tport("ap_10", PortFamily::Analysis, PortRole::Port),
                tport("ap_2", PortFamily::Analysis, PortRole::Port),
            ];
        }
        t.nodes.push(a);
    }
    let t = Arc::new(t);
    let path = format!("{ENV}.pool");
    let s = builder(&t).build_scene(&path).unwrap();
    let at = |n: &str| box_rect(&s, &format!("{path}.{n}"));
    let (a1, a2, a10) = (at("agt_1"), at("agt_2"), at("agt_10"));
    let before = |p: [f32; 4], q: [f32; 4]| (p[1], p[0]) < (q[1], q[0]);
    assert!(before(a1, a2) && before(a2, a10), "{a1:?} {a2:?} {a10:?}");
    let pin = |label: &str| {
        (1..)
            .map(Id)
            .map_while(|id| s.target(id).map(|x| (id, x)))
            .find_map(|(id, x)| match x {
                TbTarget::Pin { label: l, .. } if l == label => Some(id),
                _ => None,
            })
            .unwrap()
    };
    let (p2, p10) = (
        pin_xy(&s.render_scene, pin("ap_2")),
        pin_xy(&s.render_scene, pin("ap_10")),
    );
    assert!(p2[1] < p10[1], "ap_2 row above ap_10: {p2:?} {p10:?}");
    // deterministic
    let s2 = builder(&t).build_scene(&path).unwrap();
    assert_eq!(placement(&s), placement(&s2));
}
