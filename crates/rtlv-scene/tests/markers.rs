//! T24: unconnected markers, unused stubs, grouped tags, issues and reference seeds
//! (ADR-0011). Slang-backed tests skip with a message if slang is absent.
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::builtin_presets;
use rtlv_render::Id;
use rtlv_render::frame::{self, FrameOptions};
use rtlv_render::labels::{self, overlaps};
use rtlv_render::scene::{RectInst, style};
use rtlv_render::{Camera, Renderer, Scene, Theme};
use rtlv_scene::*;
use support::*;

fn off(b: &SceneBuilder) {
    b.set_options(SceneOptions {
        markers: false,
        ..b.options()
    });
}

fn texts(sc: &ModuleScene) -> BTreeSet<String> {
    sc.render_scene
        .text_runs
        .iter()
        .map(|t| t.text.clone())
        .collect()
}

fn marker_rects(s: &Scene) -> Vec<&RectInst> {
    s.rects
        .iter()
        .filter(|r| matches!(r.style, style::WARN_MARK | style::DIM_MARK))
        .collect()
}

/// `name of the marked item -> mark`; child pins and boxes are prefixed with the instance.
fn marked(sc: &ModuleScene) -> BTreeMap<String, Mark> {
    let ports = sc.module_ports();
    sc.marks()
        .map(|(id, m)| {
            let own = &sc.render_scene.items[id.0 as usize].name;
            let name = match sc.ids.get(id) {
                Some(IdTarget::Port { inst: Some(i), .. })
                | Some(IdTarget::Bundle { inst: Some(i), .. }) => {
                    let p = ports.iter().find(|p| p.inst == Some(*i)).unwrap();
                    format!("{}.{own}", p.inst_name)
                }
                _ => own.clone(),
            };
            (name, m.clone())
        })
        .collect()
}

fn brief(m: &BTreeMap<String, Mark>) -> Vec<(&str, Severity, bool, &str)> {
    m.iter()
        .map(|(n, m)| (n.as_str(), m.severity, m.partial, m.summary.as_str()))
        .collect()
}

/// Every marker rect belongs to a marked item and has its severity and fill.
fn consistent(sc: &ModuleScene) {
    let rects = marker_rects(&sc.render_scene);
    assert_eq!(rects.len(), sc.marks().count());
    for r in rects {
        let m = sc.mark(Id(r.id)).expect("marker without a mark");
        assert_eq!(r.style == style::WARN_MARK, m.severity == Severity::Warning);
        assert_eq!(r.param > 0.0, m.partial);
        assert!(m.affected > 0 && m.affected <= m.total);
        assert!(!matches!(
            sc.ids.get(Id(r.id)),
            Some(IdTarget::GhostPort { .. } | IdTarget::Module { .. }) | None
        ));
    }
}

#[test]
fn toggle_off_equals_the_goldens() {
    for (name, text) in golden_scenes(off) {
        let path = format!("{}/tests/golden/{name}.txt", env!("CARGO_MANIFEST_DIR"));
        let want = std::fs::read_to_string(path).unwrap();
        for (a, b) in text.lines().zip(want.lines()) {
            assert_eq!(a, b, "{name}");
        }
        assert_eq!(text.lines().count(), want.lines().count(), "{name}");
    }
}

#[test]
fn one_of_each_case_is_marked_and_nothing_else() {
    use Severity::{Info, Warning};
    let fx = mixed(true);
    let sc = fx.builder().build_root().unwrap();
    consistent(&sc);
    let m = marked(&sc);
    assert_eq!(
        brief(&m),
        vec![
            ("in_unused", Info, false, "unused"),
            ("l_und", Warning, false, "undriven"),
            ("l_unr", Info, false, "unread"),
            ("n_free", Info, false, "unused"),
            ("out_undriven", Warning, true, "2 of 4 bits undriven"),
            ("u0.a", Warning, false, "open"),
            ("u0.b", Warning, false, "undriven"),
            ("u0.y", Info, false, "open"),
            ("u0.z", Info, false, "unread"),
            ("u1.b", Warning, true, "4 of 8 bits open"),
            ("u1.z", Info, true, "4 of 8 bits unread"),
        ]
    );
    // the nets behind pins are named at the pin, the others get a stub of their own; inout,
    // unresolved and tied-by-logic items are left alone
    let t = texts(&sc);
    for want in [
        "n_und undriven",
        "n_unr unread",
        "n_free \u{b7} unused",
        "l_und \u{b7} undriven",
        "l_unr \u{b7} unread",
    ] {
        assert!(t.contains(want), "{want}: {t:?}");
    }
    for no in [
        "n_und \u{b7}",
        "n_unr \u{b7}",
        "n_z \u{b7}",
        "n_ghost",
        "pad \u{b7}",
    ] {
        assert!(!t.iter().any(|t| t.starts_with(no)), "{no}: {t:?}");
    }
    // shape and colour: two styles
    let styles: BTreeSet<u32> = marker_rects(&sc.render_scene)
        .iter()
        .map(|r| r.style)
        .collect();
    assert_eq!(styles, [style::WARN_MARK, style::DIM_MARK].into());
}

#[test]
fn unknown_connectivity_and_the_toggle_leave_the_scene_plain() {
    for fx in [
        mixed(false),
        crowd(9, 2, 3, 4, false),
        apb(&["pwdata"], false),
        rails(false),
    ] {
        let b = fx.builder();
        assert!(b.options().markers, "on by default");
        let on = b.build_root().unwrap();
        assert_eq!(on.marks().count(), 0);
        assert!(marker_rects(&on.render_scene).is_empty());
        let d = dump(&on);
        off(&b);
        assert_eq!(d, dump(&b.build_root().unwrap()));
        let all = b.design_issues().unwrap();
        assert!(all.issues.is_empty());
        assert_eq!(all.unknown.len(), all.modules);
        assert!(!b.module_issues(&fx.root()).unwrap().known);
    }
    // the toggle is part of the layout cache key: back and forth
    let fx = mixed(true);
    let b = fx.builder();
    let first = dump(&b.build_root().unwrap());
    off(&b);
    let plain = b.build_root().unwrap();
    assert_eq!(plain.marks().count(), 0);
    assert!(marker_rects(&plain.render_scene).is_empty());
    assert!(
        !texts(&plain)
            .iter()
            .any(|t| t.contains("unused \u{b7}") || t.contains("undriven") && t != "out_undriven")
    );
    // issues do not depend on it
    assert!(!b.design_issues().unwrap().issues.is_empty());
    b.set_options(SceneOptions::default());
    assert_eq!(dump(&b.build_root().unwrap()), first);
}

#[test]
fn grouped_tags_count_instead_of_naming_one_member() {
    // some, all and none of the unwired ports of a side are affected
    let fx = crowd(0, 0, 3, 4, true);
    let sc = fx.builder().build_root().unwrap();
    consistent(&sc);
    let t = texts(&sc);
    assert!(t.contains("3 of 10 inputs unused"), "{t:?}");
    assert!(t.contains("4 of 10 outputs undriven"), "{t:?}");
    assert!(
        sc.merges()
            .iter()
            .any(|m| m.label == "3 of 10 inputs unused")
    );
    let m = marked(&sc);
    assert!(m["3 of 10 inputs unused"].partial);
    assert_eq!(m["4 of 10 outputs undriven"].severity, Severity::Warning);
    let fx = crowd(0, 0, 10, 0, true);
    let sc = fx.builder().build_root().unwrap();
    let t = texts(&sc);
    assert!(t.contains("10 unused inputs"), "{t:?}");
    assert!(t.contains("10 outputs from logic"), "{t:?}");
    assert!(!marked(&sc)["10 unused inputs"].partial);
    assert_eq!(sc.marks().count(), 1);

    // a collapsed bundle of which one member feeds logic
    let fx = lazy_slave();
    let b = fx.builder();
    let sc = b.build_scene(&fx.path("twice.l0")).unwrap();
    consistent(&sc);
    let t = texts(&sc);
    assert!(t.contains("APB \u{b7} 4 of 7 unused"), "{t:?}");
    // psel, and the two outputs it drives
    assert!(t.contains("logic: 3 of 7"), "{t:?}");
    assert!(!t.iter().any(|t| t.starts_with('\u{2192}')), "{t:?}");
    off(&b);
    let plain = texts(&b.build_scene(&fx.path("twice.l0")).unwrap());
    assert!(plain.contains("APB \u{b7} 7"), "{plain:?}");
}

#[test]
fn a_partly_unconnected_bundle_looks_different_from_a_whole_one() {
    let fx = apb(&["pwdata", "prdata"], true);
    let sc = fx.builder().build_root().unwrap();
    consistent(&sc);
    let m = marked(&sc);
    let s = &m["s0.s"];
    assert_eq!((s.affected, s.total, s.partial), (2, 7, true));
    assert_eq!(s.severity, Severity::Warning);
    assert_eq!(s.summary, "2 of 7 open");
    let mst = &m["m0.m"];
    assert_eq!((mst.affected, mst.total, mst.partial), (2, 7, true));
    assert_eq!(mst.summary, "2 of 7 unconnected");
    // nothing of the slave connected: filled
    let all = [
        "psel", "penable", "pwrite", "paddr", "pwdata", "pready", "prdata",
    ];
    let fx = apb(&all, true);
    let sc = fx.builder().build_root().unwrap();
    let s = &marked(&sc)["s0.s"];
    assert_eq!((s.affected, s.total, s.partial), (7, 7, false));
    // a fully connected pair is not marked
    let fx = apb(&[], true);
    assert_eq!(fx.builder().build_root().unwrap().marks().count(), 0);
}

#[test]
fn global_rails_are_marked() {
    let fx = rails(true);
    let sc = fx.builder().build_root().unwrap();
    consistent(&sc);
    let m = marked(&sc);
    assert_eq!(m.keys().collect::<Vec<_>>(), vec!["clk"]);
    assert_eq!(m["clk"].severity, Severity::Warning);
    let (id, _) = sc.marks().next().unwrap();
    assert!(matches!(
        sc.ids.get(id),
        Some(IdTarget::Net { rail: true, .. })
    ));
    assert!(
        !texts(&sc).contains("clk \u{b7} undriven"),
        "the pill carries it"
    );
}

fn boxes(sc: &ModuleScene) -> Vec<[f32; 4]> {
    sc.movable().iter().map(|m| m.2).collect()
}

#[test]
fn many_unused_nets_merge_above_the_threshold_without_moving_anything() {
    let plain = {
        let fx = spare(0);
        let sc = fx.builder().build_root().unwrap();
        assert_eq!(sc.marks().count(), 0);
        (boxes(&sc), sc.render_scene.modules[1].rect)
    };
    for n in [1, DENSE_MAX, DENSE_MAX + 1, 300] {
        let fx = spare(n);
        let b = fx.builder();
        let sc = b.build_root().unwrap();
        consistent(&sc);
        let frame = sc.render_scene.modules[1].rect;
        assert_eq!(boxes(&sc), plain.0, "{n}: the drawing is untouched");
        assert_eq!(frame[2], plain.1[2]);
        let grown = frame[3] - plain.1[3];
        if n <= DENSE_MAX {
            assert_eq!(sc.marks().count(), n);
            assert!(texts(&sc).contains("spare_000 \u{b7} unused"));
            assert!(sc.merges().is_empty());
            assert!(sc.marks().all(|(i, _)| sc.expanded_merge(i).is_none()));
        } else {
            assert_eq!(sc.marks().count(), 1);
            let (id, mark) = sc.marks().next().unwrap();
            assert_eq!(mark.summary, format!("{n} unused signals"));
            assert_eq!((mark.severity, mark.partial), (Severity::Info, false));
            let merge = sc.merged(id).unwrap();
            assert_eq!((merge.nets.len(), merge.expanded), (n, false));
            assert_eq!(sc.expand_keys(id), vec![merge.key.clone()]);
            assert_eq!(sc.info(id).unwrap().members.len(), n);
            assert!(sc.trace(id).unwrap().contains(id));
            assert!(grown < 60.0, "one row: {grown}");
            // expanded: every stub, in rows inside the frame, and one can merge them again
            assert!(b.toggle(&merge.key));
            let open = b.build_root().unwrap();
            consistent(&open);
            assert_eq!(boxes(&open), plain.0);
            assert_eq!(open.marks().count(), n);
            let f = open.render_scene.modules[1].rect;
            let tags: Vec<[f32; 4]> = open
                .marks()
                .map(|(i, _)| {
                    assert_eq!(open.expanded_merge(i).as_ref(), Some(&merge.key));
                    open.render_scene
                        .rects
                        .iter()
                        .find(|r| r.id == i.0 && r.style == style::CHIP)
                        .unwrap()
                        .rect
                })
                .collect();
            for (k, a) in tags.iter().enumerate() {
                assert!(a[0] >= f[0] && a[0] + a[2] <= f[0] + f[2]);
                assert!(a[1] + a[3] <= f[1] + f[3]);
                assert!(a[1] >= plain.0.iter().map(|b| b[1] + b[3]).fold(0.0, f32::max));
                assert!(tags[k + 1..].iter().all(|b| !overlaps(*a, *b, 0.0)));
            }
            assert!(
                open.merges()
                    .iter()
                    .any(|m| m.key == merge.key && m.expanded)
            );
            // a box dragged down pushes the stubs, never lands on them
            let (key, _, r) = &open.movable()[0];
            let moved = open.moved(key, [r[0], r[1] + 900.0]);
            let low = moved.item_rect(key).unwrap();
            assert!(moved.marks().all(|(i, _)| {
                let q = moved
                    .render_scene
                    .rects
                    .iter()
                    .find(|r| r.id == i.0)
                    .unwrap();
                q.rect[1] > low[1] + low[3]
            }));
        }
    }
}

/// Follows `locate`, expanding what it asks for, until the item is drawn on its own.
fn reveal(b: &SceneBuilder, issue: &Issue) -> (ModuleScene, Vec<Id>) {
    b.collapse_all();
    for _ in 0..4 {
        let sc = b.build_scene(&issue.hier).unwrap();
        let f = sc.locate(issue).expect("same module");
        assert!(
            !f.ids.is_empty(),
            "{} {} not drawn",
            issue.what(),
            issue.label()
        );
        if f.expand.is_empty() {
            return (sc, f.ids);
        }
        for k in &f.expand {
            b.set_expanded(k, true);
        }
    }
    panic!("{} stays hidden", issue.label());
}

#[test]
fn issues_are_listed_sorted_and_each_one_can_be_found() {
    for fx in [
        mixed(true),
        crowd(9, 2, 3, 4, true),
        apb(&["pwdata", "prdata"], true),
        rails(true),
        lazy_slave(),
    ] {
        let b = Arc::new(fx.builder());
        // off the UI thread
        let worker = b.clone();
        let all = std::thread::spawn(move || worker.design_issues().unwrap())
            .join()
            .unwrap();
        assert!(!all.issues.is_empty() && all.unknown.is_empty());
        assert!(
            all.issues
                .windows(2)
                .all(|w| (w[0].severity, &w[0].path) <= (w[1].severity, &w[1].path))
        );
        for i in &all.issues {
            assert_eq!(i.severity, i.kind.severity());
            assert!(i.line > 0 && i.file.ends_with(".sv"), "{i:?}");
            assert!(i.msb >= i.lsb && i.msb < i.width);
            let (sc, ids) = reveal(&b, i);
            assert!(
                ids.iter().any(|&id| sc.mark(id).is_some()),
                "{} {}: no marker on {ids:?}",
                i.what(),
                i.label()
            );
        }
    }
}

#[test]
fn issue_list_of_the_mixed_design() {
    let fx = mixed(true);
    let b = fx.builder();
    let got: Vec<(Severity, &str, String)> = b
        .module_issues(&fx.root())
        .unwrap()
        .issues
        .iter()
        .map(|i| (i.severity, i.what(), i.label()))
        .collect();
    use Severity::{Info, Warning};
    let want: Vec<(Severity, &str, String)> = [
        (Warning, "open input", "u0.a"),
        (Warning, "open input", "u1.b[7:4]"),
        (Warning, "undriven", "l_und"),
        (Warning, "undriven", "n_und"),
        (Warning, "undriven output", "out_undriven[3:2]"),
        (Info, "open output", "u0.y"),
        (Info, "unused input", "in_unused"),
        (Info, "unread", "l_unr"),
        (Info, "unread", "n_unr"),
        (Info, "unread", "n_z[7:4]"),
        (Info, "unused", "n_free"),
    ]
    .map(|(s, w, l)| (s, w, l.to_string()))
    .into();
    assert_eq!(got, want);
    // an issue of another module has no place here
    let lazy = lazy_slave();
    let other = lazy.builder().design_issues().unwrap().issues.remove(0);
    assert_eq!(b.build_root().unwrap().locate(&other), None);
    // each unique module once, at its first instance
    let b = lazy.builder();
    let all = b.design_issues().unwrap();
    assert_eq!(all.modules, 2);
    let forgotten: Vec<&Issue> = all
        .issues
        .iter()
        .filter(|i| i.name == "forgotten")
        .collect();
    assert_eq!(forgotten.len(), 1);
    assert_eq!(forgotten[0].path, "twice.l0");
    // asked about the other instance, it is reported there
    let there = b.module_issues(&lazy.path("twice.l1")).unwrap();
    assert!(there.issues.iter().all(|i| i.path == "twice.l1"));
}

fn item(sc: &ModuleScene, name: &str) -> Id {
    marked_ids(sc)[name]
}

fn marked_ids(sc: &ModuleScene) -> BTreeMap<String, Id> {
    sc.marks()
        .map(|(i, _)| (sc.render_scene.items[i.0 as usize].name.clone(), i))
        .collect()
}

/// `(hierarchy depth, net name, bits)`.
type Seed = (usize, String, Option<(u32, u32)>);

#[test]
fn reference_seeds_name_the_signal_behind_every_kind_of_item() {
    let fx = mixed(true);
    let b = fx.builder();
    let sc = b.build_root().unwrap();
    let seed = |id: Id| -> Vec<Seed> {
        sc.reference_seeds(id)
            .into_iter()
            .map(|s| {
                fx.design.references(&s.hier, s.net, s.bits).unwrap();
                (s.hier.insts.len(), s.name, s.bits)
            })
            .collect()
    };
    // stub, boundary port, child pin (open: seeded in the child)
    assert_eq!(seed(item(&sc, "n_free")), vec![(0, "n_free".into(), None)]);
    assert_eq!(
        seed(item(&sc, "in_unused")),
        vec![(0, "in_unused".into(), None)]
    );
    assert_eq!(seed(item(&sc, "a")), vec![(1, "a".into(), None)]);
    // a pin of an unresolved child: the nets connected to it
    let ghost = (1..sc.ids.len() as u32)
        .map(Id)
        .find(|&i| matches!(sc.ids.get(i), Some(IdTarget::GhostPort { .. })))
        .unwrap();
    assert_eq!(seed(ghost), vec![(0, "n_ghost".into(), None)]);
    assert!(sc.reference_seeds(Id(0)).is_empty());
    assert!(sc.reference_seeds(sc.box_ids()[0]).is_empty());
    // wires, bundles, rails, merged stubs, and a partial stub with its bits
    let fx = apb(&["pwdata"], true);
    let sc = fx.builder().build_root().unwrap();
    let all: Vec<usize> = (1..sc.ids.len() as u32)
        .map(Id)
        .filter(|&i| {
            matches!(
                sc.ids.get(i),
                Some(IdTarget::Edge { .. } | IdTarget::Bundle { .. })
            )
        })
        .map(|i| sc.reference_seeds(i).len())
        .collect();
    assert_eq!(all, vec![7, 7, 6]);
    let fx = rails(true);
    let sc = fx.builder().build_root().unwrap();
    let (rail, _) = sc.marks().next().unwrap();
    assert_eq!(sc.reference_seeds(rail)[0].name, "clk");
    let fx = spare(9);
    let sc = fx.builder().build_root().unwrap();
    let (group, _) = sc.marks().next().unwrap();
    assert_eq!(sc.reference_seeds(group).len(), 9);
    let mut m = M::new("bits");
    let n = m.net("bus", 8);
    m.assign((n, 7, 0), &[]);
    let y = m.port("y", PortDir::Output, 4);
    m.assign((y, 3, 0), &[(n, 3, 0)]);
    let top = m.build(true);
    let fx = Fx::new(&[&top]);
    let sc = fx.builder().build_root().unwrap();
    let id = item(&sc, "bus");
    assert!(texts(&sc).contains("bus[7:4] \u{b7} unread"));
    let s = &sc.reference_seeds(id)[0];
    assert_eq!((s.name.as_str(), s.bits), ("bus[7:4]", Some((4, 7))));
}

#[test]
fn marker_scenes_keep_labels_apart() {
    for fx in [
        mixed(true),
        crowd(9, 2, 3, 4, true),
        apb(&["pwdata"], true),
        rails(true),
        spare(40),
    ] {
        let b = fx.builder();
        for expand in [false, true] {
            if expand {
                for m in b.build_root().unwrap().merges() {
                    b.set_expanded(&m.key, true);
                }
            }
            let sc = b.build_root().unwrap();
            check_labels(&sc.render_scene);
        }
    }
}

fn check_labels(s: &Scene) {
    for z in [0.0, 0.5, 0.8, 1.0, 2.0] {
        let mut cam = Camera::new(s, [1400.0, 900.0]);
        if z > 0.0 {
            cam.zoom = z;
        }
        let fp = frame::compute(s, &cam, &FrameOptions::default());
        let list = labels::place(s, &cam, &fp.params);
        for (k, a) in list.iter().enumerate() {
            for b in &list[k + 1..] {
                assert!(
                    !overlaps(a.area(), b.area(), 1.0),
                    "`{}` over `{}` at {z}",
                    s.text_runs[a.run].text,
                    s.text_runs[b.run].text
                );
            }
        }
    }
}

// ------------------------------------------------------------------ real source

fn built(files: &[PathBuf], top: &str) -> Option<(tempfile::TempDir, Arc<Design>)> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(
        &SlangConfig {
            files: files.to_vec(),
            top: Some(top.into()),
            ..Default::default()
        },
        dir.path(),
    )
    .expect("build_design");
    let design = Arc::new(Design::open(&out.index_path).unwrap());
    Some((dir, design))
}

fn builder(d: &Arc<Design>) -> SceneBuilder {
    SceneBuilder::new(d.clone(), builtin_presets(), SceneOptions::default())
}

fn listed(all: &DesignIssues) -> Vec<String> {
    all.issues
        .iter()
        .map(|i| format!("{}: {} {}", i.path, i.what(), i.label()))
        .collect()
}

#[test]
fn real_source_marks_exactly_the_unconnected_items() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/markers.sv");
    let Some((_dir, design)) = built(&[file], "mk_top") else {
        return;
    };
    let b = builder(&design);
    let sc = b.build_root().unwrap();
    consistent(&sc);
    use Severity::{Info, Warning};
    // `.a(1'b0)`, partly constant `.b`, the inout pad, the interface and the unresolved child
    // carry nothing
    assert_eq!(
        brief(&marked(&sc)),
        vec![
            ("in_unused", Info, false, "unused"),
            ("n_free", Info, false, "unused"),
            ("out_part", Warning, true, "2 of 4 bits undriven"),
            ("u_open.a", Warning, false, "open"),
            ("u_open.b", Warning, false, "undriven"),
            ("u_open.y", Info, false, "open"),
            ("u_open.z", Info, false, "unread"),
            ("u_tied.z", Info, true, "4 of 8 bits unread"),
        ]
    );
    let all = b.design_issues().unwrap();
    assert_eq!(
        listed(&all),
        [
            "mk_top: open input u_open.a",
            "mk_top: undriven n_und",
            "mk_top: undriven output out_part[3:2]",
            "mk_top: open output u_open.y",
            "mk_top: unused input in_unused",
            "mk_top: unread n_unr",
            "mk_top: unread n_z[7:4]",
            "mk_top: unused n_free",
        ]
    );
    assert_eq!(
        all.unknown,
        vec![("bus_if".to_string(), "mk_top.the_bus".to_string())]
    );
    // `.a()` is not drawn as a constant any more, `.a(1'b0)` still is
    assert_eq!(
        sc.render_scene
            .text_runs
            .iter()
            .filter(|t| t.text == "const")
            .count(),
        1
    );
    // the open pin points at its connection
    assert!(all.issues[0].file.ends_with("markers.sv") && all.issues[0].line == 38);
    for i in &all.issues {
        reveal(&b, i);
    }
}

fn mini_riscv_files() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/mini_riscv");
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sv"))
        .collect();
    v.sort();
    v
}

#[test]
fn mini_riscv_has_no_false_positives() {
    let Some((_dir, design)) = built(&mini_riscv_files(), "rv_top") else {
        return;
    };
    let b = builder(&design);
    let all = b.design_issues().unwrap();
    assert!(all.unknown.is_empty(), "{:?}", all.unknown);
    assert_eq!(all.modules, 11);
    assert!(all.issues.iter().all(|i| i.severity == Severity::Info));
    // Every entry, checked against the source:
    let mut want = vec![
        // the ROM is indexed with imem_addr[9:2] only
        "rv_top: unread imem_addr[1:0]",
        "rv_top: unread imem_addr[31:10]",
        // the bridge declares apb_pslverr and never reads it
        "rv_top.u_bridge: unused input apb_pslverr",
        // ALU flags and CSR values are connected and never used (branches compare themselves)
        "rv_top.u_core: unread alu_lt",
        "rv_top.u_core: unread alu_ltu",
        "rv_top.u_core: unread alu_zero",
        "rv_top.u_core: unread csr_mepc",
        "rv_top.u_core: unread csr_mie",
        // the decoder's CSR address is not taken further
        "rv_top.u_core: unread dec_csr_addr",
        // ex_mem_q.ctrl: illegal, is_ext, csr_imm, csr_op [5:1]; branch [8];
        // use_pc, use_imm, alu_op [20:15] are not used after the execute stage
        "rv_top.u_core: unread ex_mem_q[5:1]",
        "rv_top.u_core: unread ex_mem_q[8]",
        "rv_top.u_core: unread ex_mem_q[20:15]",
        // ext_rsp.busy
        "rv_top.u_core: unread ext_rsp[32]",
        // only funct7[5] is decoded
        "rv_top.u_core.u_dec: unread f7[4:0]",
        "rv_top.u_core.u_dec: unread f7[6]",
        // only prod[31:0] is accumulated
        "rv_top.u_core.u_ext: unread prod[63:32]",
        // req.funct7
        "rv_top.u_core.u_ext: unused input req[70:64]",
        // the GPIO has one register: no address decode; N = 8 bits of write data
        "rv_top.u_gpio: unused input s_paddr",
        "rv_top.u_gpio: unused input s_pwdata[31:8]",
        // the timer decodes s_paddr[3:2] only
        "rv_top.u_timer: unused input s_paddr[1:0]",
        "rv_top.u_timer: unused input s_paddr[31:4]",
        // the crossbar is purely combinational
        "rv_top.u_xbar: unused input clk",
        "rv_top.u_xbar: unused input rst_n",
    ];
    let mut got = listed(&all);
    got.sort();
    want.sort_unstable();
    assert_eq!(got, want);
    // nothing in any scene is marked a warning; the top shows its one partly read bus
    let root = b.build_root().unwrap();
    assert_eq!(
        brief(&marked(&root)),
        vec![(
            "u_core.imem_addr",
            Severity::Info,
            true,
            "24 of 32 bits unread"
        )]
    );
    for i in &all.issues {
        let sc = b.build_scene(&i.hier).unwrap();
        consistent(&sc);
        assert!(sc.marks().all(|(_, m)| m.severity == Severity::Info));
        reveal(&b, i);
    }
}

// ------------------------------------------------------------------ large designs

fn external(var: &str) -> Option<Arc<Design>> {
    let p = std::env::var(var).ok()?;
    Some(Arc::new(Design::open(p).expect("open index")))
}

/// Every module of the design builds with and without markers; what it costs. Set
/// `RTLV_IBEX_INDEX` / `RTLV_CVA6_INDEX`.
#[test]
fn large_designs_and_cost() {
    use std::time::Instant;
    for var in ["RTLV_IBEX_INDEX", "RTLV_CVA6_INDEX"] {
        let Some(design) = external(var) else {
            continue;
        };
        let t = Instant::now();
        let b = builder(&design);
        let all = b.design_issues().unwrap();
        let cold = t.elapsed();
        let t = Instant::now();
        b.design_issues().unwrap();
        let warm = t.elapsed();
        let mut paths: BTreeMap<ModuleKey, HierPath> = BTreeMap::new();
        let mut keys = vec![HierPath {
            root: design.roots()[0].1,
            insts: vec![],
        }];
        let mut k = 0;
        while k < keys.len() {
            let h = keys[k].clone();
            k += 1;
            let Some(Some(key)) = design.module_chain(&h).unwrap().last().copied() else {
                continue;
            };
            if paths.contains_key(&key) {
                continue;
            }
            paths.insert(key, h.clone());
            for (n, i) in design.module(&key).unwrap().instances.iter().enumerate() {
                if matches!(i.child, ChildRef::Resolved { .. }) {
                    let mut c = h.clone();
                    c.insts.push(InstId(n as u32));
                    keys.push(c);
                }
            }
        }
        // connectivity alone, on a freshly opened design with every module loaded
        let fresh = external(var).unwrap();
        for k in paths.keys() {
            fresh.module(k).unwrap();
        }
        let mut worst = (std::time::Duration::ZERO, String::new());
        let t = Instant::now();
        for k in paths.keys() {
            let one = Instant::now();
            fresh.connectivity(k).unwrap();
            if one.elapsed() > worst.0 {
                worst = (
                    one.elapsed(),
                    fresh.module(k).unwrap().def_name().to_string(),
                );
            }
        }
        println!(
            "{var}: {} modules ({} unknown), {} issues ({} warnings); connectivity {:?} total, \
             worst {:?} ({}); design_issues cold {cold:?}, warm {warm:?}",
            all.modules,
            all.unknown.len(),
            all.issues.len(),
            all.issues
                .iter()
                .filter(|i| i.severity == Severity::Warning)
                .count(),
            t.elapsed(),
            worst.0,
            worst.1,
        );
        let mut times = [Vec::new(), Vec::new()];
        let mut marks = 0;
        for (n, on) in [false, true].into_iter().enumerate() {
            for _ in 0..3 {
                let b = builder(&design);
                b.set_options(SceneOptions {
                    markers: on,
                    ..SceneOptions::default()
                });
                let t = Instant::now();
                for h in paths.values() {
                    let sc = b.build_scene(h).unwrap();
                    if on {
                        consistent(&sc);
                        marks += sc.marks().count();
                    }
                }
                times[n].push(t.elapsed());
            }
            times[n].sort();
        }
        println!(
            "{var}: all scenes, median of 3: plain {:?}, with markers {:?} ({} marks)",
            times[0][1],
            times[1][1],
            marks / 3
        );
        // every issue can be found
        let b = builder(&design);
        let mut unmarked = Vec::new();
        for i in &all.issues {
            let (sc, ids) = reveal(&b, i);
            if !ids.iter().any(|&id| sc.mark(id).is_some()) {
                unmarked.push(format!("{} {} {}", i.path, i.what(), i.label()));
            }
        }
        assert!(unmarked.is_empty(), "{unmarked:#?}");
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

/// Writes `t24-*.png`. Skipped unless `RTLV_SNAP_DIR` is set.
#[test]
fn snapshots() {
    let Ok(dir) = std::env::var("RTLV_SNAP_DIR") else {
        return;
    };
    let (w, h) = (1400u32, 900u32);
    let mut r = match Renderer::new_headless(w, h, std::env::var("RTLV_GPU").is_err()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("SKIPPED: no wgpu adapter available ({e})");
            return;
        }
    };
    r.set_transitions_enabled(false);
    let mut shot = |name: &str, s: &Scene, zoom: Option<([f32; 2], f32)>| {
        for (suffix, theme) in [("dark", Theme::dark()), ("light", Theme::light())] {
            let mut cam = Camera::new(s, [w as f32, h as f32]);
            if let Some((at, z)) = zoom {
                cam.target = glam::Vec2::from(at);
                cam.zoom = z;
            }
            r.render(s, &cam, &theme).unwrap();
            save_png(
                &dir,
                &format!("t24-{name}-{suffix}"),
                w,
                h,
                &r.read_rgba().unwrap(),
            );
        }
    };
    let centre = |sc: &ModuleScene, id: Id| {
        let q = sc
            .render_scene
            .rects
            .iter()
            .find(|r| r.id == id.0)
            .unwrap()
            .rect;
        [q[0], q[1]]
    };
    let fx = mixed(true);
    let sc = fx.builder().build_root().unwrap();
    shot("mixed", &sc.render_scene, None);
    if let Some(a) = sc.marks().find(|(_, m)| m.summary == "open") {
        let at = centre(&sc, a.0);
        shot(
            "mixed-near",
            &sc.render_scene,
            Some(([at[0] + 150.0, at[1] + 60.0], 2.4)),
        );
    }
    let fx = crowd(9, 2, 3, 4, true);
    shot(
        "crowd",
        &fx.builder().build_root().unwrap().render_scene,
        None,
    );
    let fx = apb(&["pwdata", "prdata"], true);
    shot(
        "apb",
        &fx.builder().build_root().unwrap().render_scene,
        None,
    );
    if let Some(d) = external("RTLV_IBEX_INDEX") {
        let b = builder(&d);
        for (name, path) in [
            ("ibex-top", "ibex_top"),
            ("ibex-core", "ibex_top.u_ibex_core"),
            ("ibex-id", "ibex_top.u_ibex_core.id_stage_i"),
        ] {
            let sc = b.build_scene(&d.resolve(path).unwrap().hier).unwrap();
            let s = &sc.render_scene;
            shot(name, s, None);
            let f = s.modules[1].rect;
            shot(
                &format!("{name}-bottom"),
                s,
                Some(([f[0] + 560.0, f[1] + f[3] - 330.0], 1.2)),
            );
        }
    }
    if let Some(d) = external("RTLV_CVA6_INDEX") {
        let b = builder(&d);
        let top = b.build_root().unwrap();
        shot("cva6-top", &top.render_scene, None);
        let all = b.design_issues().unwrap();
        let mut per: BTreeMap<&str, (usize, &HierPath)> = BTreeMap::new();
        for i in &all.issues {
            per.entry(&i.path).or_insert((0, &i.hier)).0 += 1;
        }
        let mut busy: Vec<_> = per.into_iter().collect();
        busy.sort_by_key(|b| std::cmp::Reverse(b.1.0));
        for (k, (path, (n, hier))) in busy.iter().take(2).enumerate() {
            println!("cva6-busy{k}: {path} ({n} issues)");
            let sc = b.build_scene(hier).unwrap();
            let s = &sc.render_scene;
            shot(&format!("cva6-busy{k}"), s, None);
            let f = s.modules[1].rect;
            shot(
                &format!("cva6-busy{k}-bottom"),
                s,
                Some(([f[0] + 560.0, f[1] + f[3] - 330.0], 1.2)),
            );
        }
        if let Ok(r) = d.resolve("cva6_example_obi.i_cva6_pipeline") {
            shot(
                "cva6-pipeline",
                &b.build_scene(&r.hier).unwrap().render_scene,
                None,
            );
        }
    }
}
