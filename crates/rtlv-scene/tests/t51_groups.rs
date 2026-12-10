//! T51b: instance groups on the canvas (ADR-0015). A CVA6-like testbench top: a DUT, 110
//! instances of one interface (`rvfi_csr_<k>_if`, member `rdata` driven by the DUT) and 6 of
//! another; a monitor reads one member.
mod support;

use std::collections::BTreeSet;

use rtlv_db::*;
use rtlv_render::Id;
use rtlv_scene::*;
use support::*;

const N: usize = 110;
const TOP: &str = "uvmt_tb";

struct Tb {
    fx: Fx,
    dut: InstId,
    drv: InstId,
    mon: InstId,
    /// Member `rdata` net of each csr interface.
    rdata: Vec<NetId>,
    csr: Vec<InstId>,
    others: Vec<InstId>,
}

fn tb() -> Tb {
    let mut i = M::new("uvma_rvfi_csr_if");
    i.port("clk", PortDir::Input, 1);
    i.port("data", PortDir::Input, 8);
    i.net("rdata", 32);
    let csr_if = i.build(true);

    let mut o = M::new("uvma_clknrst_if");
    o.port("clk", PortDir::Input, 1);
    o.port("data", PortDir::Input, 8);
    let other_if = o.build(true);

    let mut d = M::new("cva6");
    d.port("clk_i", PortDir::Input, 1);
    for k in 0..N {
        d.port(&format!("csr{k}_o"), PortDir::Output, 32);
    }
    for k in 0..6 {
        d.port(&format!("o{k}_o"), PortDir::Output, 8);
    }
    let dut_db = d.build(true);

    let mut dr = M::new("driver");
    dr.port("bcast_o", PortDir::Output, 8);
    let drv_db = dr.build(true);

    let mut mo = M::new("monitor");
    mo.port("in_i", PortDir::Input, 32);
    let mon_db = mo.build(true);

    let mut m = M::new(TOP);
    let clk = m.net("clk", 1);
    let dut = m.inst("u_dut", &dut_db);
    m.wire(dut, 0, clk, 1);
    let t32 = m.b.scalar(32, false);
    let bcast = m.net("bcast", 8);
    let mut rdata = Vec::new();
    let mut csr = Vec::new();
    // declared in a shuffled order: groups list members in natural order whatever the order
    let mut order: Vec<usize> = (0..N).collect();
    order.reverse();
    let mut by_k = vec![InstId(0); N];
    for &k in &order {
        let u = m.inst(&format!("rvfi_csr_{k}_if"), &csr_if);
        by_k[k] = u;
    }
    for (k, &u) in by_k.iter().enumerate() {
        m.wire(u, 0, clk, 1);
        // the driver feeds the first 5 (more would make it a global net)
        if k < 5 {
            m.wire(u, 1, bcast, 8);
        }
        let loc = m.b.loc("m.sv", 900 + k as u32, 3);
        let net = m.b.add_iface_member_net(u, "rdata", t32, loc);
        m.wire(dut, 1 + k as u32, net, 32);
        rdata.push(net);
        csr.push(u);
    }
    let mut others = Vec::new();
    for k in 0..6 {
        let u = m.inst(&format!("clknrst_{k}_if"), &other_if);
        let n = m.net(&format!("o{k}"), 8);
        m.wire(u, 0, clk, 1);
        m.wire(u, 1, n, 8);
        m.wire(dut, 1 + N as u32 + k, n, 8);
        others.push(u);
    }
    let drv = m.inst("u_drv", &drv_db);
    m.wire(drv, 0, bcast, 8);
    let mon = m.inst("u_mon", &mon_db);
    m.wire(mon, 0, rdata[5], 32);
    let top = m.build(true);
    Tb {
        fx: Fx::new(&[&csr_if, &other_if, &dut_db, &drv_db, &mon_db, &top]),
        dut,
        drv,
        mon,
        rdata,
        csr,
        others,
    }
}

fn rect_of(sc: &ModuleScene, id: Id) -> [f32; 4] {
    sc.movable()
        .iter()
        .find(|m| m.1 == id)
        .map(|m| m.2)
        .expect("movable box")
}

/// Ids of the wires (drawn edges) carrying `net`.
fn wires(sc: &ModuleScene, net: NetId) -> BTreeSet<Id> {
    sc.ids
        .net_ids(net)
        .iter()
        .copied()
        .filter(|id| sc.render_scene.edges.iter().any(|e| e.id == id.0))
        .filter(|id| {
            matches!(
                sc.ids.get(*id),
                Some(IdTarget::Net { rail: false, .. } | IdTarget::Edge { .. })
            )
        })
        .filter(|id| {
            sc.render_scene.items[id.0 as usize].kind != rtlv_render::scene::ItemKind::Port
        })
        .collect()
}

/// The instances the scene draws a box for.
fn inst_boxes(sc: &ModuleScene) -> BTreeSet<InstId> {
    sc.box_ids()
        .iter()
        .filter_map(|id| match sc.ids.get(*id) {
            Some(IdTarget::Module { inst: Some(i) }) => Some(*i),
            _ => None,
        })
        .collect()
}

#[test]
fn collapsed_by_default_one_group_box_and_merged_wires() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_root().unwrap();
    let g = sc.groups();
    assert_eq!(g.len(), 1, "6 instances stay single (threshold 8)");
    let g = &g[0];
    assert_eq!(g.label, "rvfi_csr_*_if");
    assert_eq!(g.def, "uvma_rvfi_csr_if");
    assert_eq!(g.members.len(), N);
    assert!(g.id.starts_with("auto:") && !g.user && !g.expanded);
    // natural order
    let want: Vec<String> = (0..N).map(|k| format!("rvfi_csr_{k}_if")).collect();
    assert_eq!(g.members, want);
    assert_eq!(g.insts, t.csr);
    // (the focus frame) + one group box + the 6 singles + DUT, driver and monitor
    assert_eq!(sc.box_ids().len(), 1 + 1 + 6 + 3);
    let boxed = inst_boxes(&sc);
    assert!(t.others.iter().all(|i| boxed.contains(i)));
    assert!(boxed.contains(&t.dut) && boxed.contains(&t.mon));
    assert!(t.csr.iter().all(|i| !boxed.contains(i)));
    let gbox = g.box_id.expect("group box");
    assert!(sc.box_ids().contains(&gbox));
    assert!(matches!(
        sc.ids.get(gbox),
        Some(IdTarget::Group { group: 0 })
    ));
    // every member resolves to the group box
    assert!(t.csr.iter().all(|i| sc.ids.inst_id(*i) == Some(gbox)));
    // title and subtitle
    let texts: Vec<&str> = sc
        .render_scene
        .text_runs
        .iter()
        .filter(|r| r.id == gbox.0)
        .map(|r| r.text.as_str())
        .collect();
    assert!(texts.contains(&"rvfi_csr_*_if"), "{texts:?}");
    assert!(texts.contains(&"\u{d7}110 uvma_rvfi_csr_if"), "{texts:?}");
    // the member pins merge into one `rdata ×110` pin; the 110 DUT wires into one merged wire
    let pin_names: Vec<&str> = sc
        .render_scene
        .items
        .iter()
        .enumerate()
        .filter(|(i, _)| sc.ids.is_group_pin(Id(*i as u32)))
        .map(|(_, it)| it.name.as_str())
        .collect();
    // clk is a rail; rdata only runs through the merged DUT wire
    assert_eq!(pin_names, ["data"], "union of member pins by name");
    let data_label = sc
        .render_scene
        .text_runs
        .iter()
        .any(|r| r.text == "[7:0] \u{d7}5");
    assert!(
        data_label,
        "merged pin shows how many members connect there"
    );
    let dut_wires: BTreeSet<Id> = t.rdata.iter().flat_map(|n| wires(&sc, *n)).collect();
    assert_eq!(
        dut_wires.len(),
        2,
        "one merged DUT wire + the monitor wire: {dut_wires:?}"
    );
    // the merged wire is labelled with its count
    assert!(
        sc.bundled_edges().iter().any(|e| e.0 == N),
        "{:?}",
        sc.bundled_edges()
    );
    // 6 others + DUT->group merged + DUT->monitor + driver->group (clk is a rail)
    assert_eq!(sc.layout.group_count(), 6 + 3);
    // hit testing: box and chevron
    let hit = sc.group_hit(gbox).unwrap();
    assert_eq!((hit.index, hit.chevron, hit.expanded), (0, false, false));
    let chev = g.chevron.expect("chevron");
    let hit = sc.group_hit(chev).unwrap();
    assert!(hit.chevron && hit.id == g.id);
    assert!(sc.group_hit(sc.ids.inst_id(t.dut).unwrap()).is_none());
    // the chevron sits inside the box
    let r = rect_of(&sc, gbox);
    let c = sc
        .render_scene
        .rects
        .iter()
        .find(|q| q.id == chev.0)
        .unwrap()
        .rect;
    assert!(c[0] >= r[0] && c[0] + c[2] <= r[0] + r[2] && c[1] >= r[1]);
    // info
    let info = sc.info(gbox).unwrap();
    assert_eq!((info.name.as_str(), info.child_count), ("rvfi_csr_*_if", N));
    assert_eq!(info.members.len(), N);
}

#[test]
fn trace_of_a_member_net_lights_the_collapsed_box_and_its_wire() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_root().unwrap();
    let gbox = sc.groups()[0].box_id.unwrap();
    // the monitor's input wire carries rdata of member 5
    let mon_wire = *wires(&sc, t.rdata[5])
        .iter()
        .find(|id| matches!(sc.ids.get(**id), Some(IdTarget::Net { .. })))
        .expect("monitor wire");
    let hl = sc.trace(mon_wire).unwrap();
    assert!(hl.contains(gbox), "group box lit");
    assert!(hl.contains(mon_wire));
    let merged: Vec<Id> = wires(&sc, t.rdata[5])
        .into_iter()
        .filter(|id| matches!(sc.ids.get(*id), Some(IdTarget::Edge { .. })))
        .collect();
    assert_eq!(merged.len(), 1);
    assert!(hl.contains(merged[0]), "merged DUT wire lit");
    // from the monitor pin as well
    let mon_pin = sc.ids.port_id(Some(t.mon), PortId(0)).unwrap();
    let hl = sc.trace(mon_pin).unwrap();
    assert!(hl.contains(gbox));
    // tracing the merged pin of the group follows every member
    let data_pin = (0..sc.ids.len() as u32)
        .map(Id)
        .find(|id| sc.ids.is_group_pin(*id) && sc.render_scene.items[id.0 as usize].name == "data")
        .unwrap();
    let hl = sc.trace(data_pin).unwrap();
    assert!(hl.contains(gbox) && hl.contains(data_pin));
    let dut_bcast = sc.ids.port_id(Some(t.drv), PortId(0)).unwrap();
    assert!(hl.contains(dut_bcast), "the driving pin");
    // and from the driver: the broadcast lights the group box and its pin
    let hl = sc.trace(dut_bcast).unwrap();
    assert!(hl.contains(gbox) && hl.contains(data_pin));
}

#[test]
fn expanded_shows_every_member_in_a_grid_inside_a_frame() {
    let t = tb();
    let b = t.fx.builder();
    let id = b.build_root().unwrap().groups()[0].id.clone();
    assert!(b.toggle_group(TOP, &id));
    assert!(b.is_group_expanded(TOP, &id));
    let sc = b.build_root().unwrap();
    let g = &sc.groups()[0];
    assert!(g.expanded);
    assert_eq!(sc.box_ids().len(), 1 + N + 6 + 3);
    let frame = g.rect.expect("frame rect");
    let fid = g.box_id.unwrap();
    assert!(!sc.box_ids().contains(&fid), "the frame is not a box");
    assert!(sc.group_hit(fid).unwrap().expanded);
    assert!(sc.group_hit(g.chevron.unwrap()).unwrap().chevron);
    // sqrt(110) -> 11 columns, natural order, row by row
    let rects: Vec<[f32; 4]> = t
        .csr
        .iter()
        .map(|i| rect_of(&sc, sc.ids.inst_id(*i).unwrap()))
        .collect();
    for (k, r) in rects.iter().enumerate() {
        assert!(
            r[0] >= frame[0]
                && r[1] >= frame[1]
                && r[0] + r[2] <= frame[0] + frame[2]
                && r[1] + r[3] <= frame[1] + frame[3],
            "member {k} outside the frame"
        );
        let (row, col) = (k / 11, k % 11);
        if col > 0 {
            assert_eq!(r[1], rects[k - 1][1], "row of {k}");
            assert!(r[0] > rects[k - 1][0] + rects[k - 1][2]);
        }
        if row > 0 {
            assert_eq!(r[0], rects[k - 11][0], "column of {k}");
            assert!(r[1] > rects[k - 11][1]);
        }
    }
    // members keep their own wires: one per member net
    let per: BTreeSet<Id> = t.rdata.iter().flat_map(|n| wires(&sc, *n)).collect();
    assert_eq!(per.len(), N + 1, "{} wires", per.len());
    // outside boxes stay out of the frame
    for i in t.others.iter().chain([&t.dut, &t.drv, &t.mon]) {
        let r = rect_of(&sc, sc.ids.inst_id(*i).unwrap());
        let apart = r[0] + r[2] <= frame[0]
            || r[0] >= frame[0] + frame[2]
            || r[1] + r[3] <= frame[1]
            || r[1] >= frame[1] + frame[3];
        assert!(apart, "{i:?} overlaps the frame");
    }
    // the frame header carries the label
    assert!(
        sc.render_scene
            .text_runs
            .iter()
            .any(|r| r.id == fid.0 && r.text == "rvfi_csr_*_if")
    );
    // collapse again
    assert!(!b.toggle_group(TOP, &id));
    assert_eq!(b.build_root().unwrap().box_ids().len(), 1 + 1 + 6 + 3);
}

#[test]
fn lossless_expand_all_equals_the_ungrouped_instance_set() {
    let t = tb();
    let b = t.fx.builder();
    let id = b.build_root().unwrap().groups()[0].id.clone();
    b.set_group_expanded(TOP, &id, true);
    let expanded = inst_boxes(&b.build_root().unwrap());
    // dismissing the group shows the plain scene
    let b2 = t.fx.builder();
    assert!(b2.ungroup(TOP, &id));
    let plain = b2.build_root().unwrap();
    assert!(plain.groups().is_empty());
    let all: BTreeSet<InstId> = (0..N as u32 + 9).map(InstId).collect();
    assert_eq!(inst_boxes(&plain), all);
    assert_eq!(expanded, all);
    // collapsed: every instance is a box or in exactly one group
    let sc = t.fx.builder().build_root().unwrap();
    let mut seen = inst_boxes(&sc);
    for g in sc.groups() {
        for i in g.insts {
            assert!(seen.insert(i), "{i:?} twice");
        }
    }
    assert_eq!(seen, all);
}

#[test]
fn deterministic() {
    let t = tb();
    for expand in [false, true] {
        let dumps: Vec<String> = (0..2)
            .map(|_| {
                let b = t.fx.builder();
                if expand {
                    let id = b.build_root().unwrap().groups()[0].id.clone();
                    b.set_group_expanded(TOP, &id, true);
                }
                dump(&b.build_root().unwrap())
            })
            .collect();
        assert_eq!(dumps[0], dumps[1], "expanded={expand}");
    }
}

#[test]
fn user_groups_ungroup_reveal_and_reset() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_root().unwrap();
    // select two single boxes and group them
    let sel: Vec<Id> = t.others[..2]
        .iter()
        .map(|i| sc.ids.inst_id(*i).unwrap())
        .collect();
    let names = sc.instance_names(&sel);
    assert_eq!(names, ["clknrst_0_if", "clknrst_1_if"]);
    let id = b.create_group(TOP, None, &names).unwrap();
    assert_eq!(id, "user:group");
    assert_eq!(b.group_prefs(TOP).groups.len(), 1);
    let sc = b.build_root().unwrap();
    let g = sc.groups();
    assert_eq!(g.len(), 2);
    assert!(g[0].user && g[0].id == id && g[0].members == names);
    assert_eq!(sc.box_ids().len(), 1 + 2 + 4 + 3);
    // selecting the collapsed auto group selects its members
    let auto = &g[1];
    assert_eq!(sc.instance_names(&[auto.box_id.unwrap()]).len(), N);
    // reveal: the collapsed group hiding a member
    assert_eq!(sc.reveal(t.csr[7]), Some(auto.id.clone()));
    assert_eq!(sc.reveal(t.dut), None);
    assert_eq!(sc.group_of(t.csr[7]), Some(auto.id.as_str()));
    b.set_group_expanded(TOP, &auto.id, true);
    let sc = b.build_root().unwrap();
    assert_eq!(sc.reveal(t.csr[7]), None);
    assert!(sc.ids.inst_id(t.csr[7]).is_some());
    // ungroup: the user group goes, the auto group is dismissed
    assert!(b.ungroup(TOP, &id));
    assert!(b.ungroup(TOP, &auto.id));
    assert!(!b.is_group_expanded(TOP, &auto.id));
    assert!(!b.ungroup(TOP, "u_dut"));
    let p = b.group_prefs(TOP);
    assert!(p.groups.is_empty() && p.dismissed_groups == [auto.id.clone()]);
    assert!(b.build_root().unwrap().groups().is_empty());
    // reset layout restores the automatic groups
    assert!(b.reset_positions(TOP));
    assert!(b.group_prefs(TOP).is_empty());
    assert_eq!(b.build_root().unwrap().groups().len(), 1);
    assert_eq!(b.create_group(TOP, Some("x"), &[]), None);
}

#[test]
fn group_positions_and_prefs_persist_in_the_project_file() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_root().unwrap();
    let g = sc.groups()[0].clone();
    // drag the collapsed box: keyed by group id
    let gbox = g.box_id.unwrap();
    assert_eq!(sc.drag_key(gbox), Some(g.id.as_str()));
    assert_eq!(sc.drag_key(g.chevron.unwrap()), Some(g.id.as_str()));
    let r = sc.item_rect(&g.id).unwrap();
    let to = [r[0] + 300.0, r[1] + 500.0];
    let live = sc.moved(&g.id, to);
    assert_eq!(&live.item_rect(&g.id).unwrap()[..2], &to);
    b.set_position(TOP, &g.id, to);
    b.create_group(
        TOP,
        Some("pair"),
        &["clknrst_0_if".into(), "clknrst_1_if".into()],
    );
    let json = b.arrangement().to_json();
    assert!(
        json.contains("\"groups\"") && json.contains(&g.id),
        "{json}"
    );
    let back = Arrangement::from_json(&json).unwrap();
    assert_eq!(back, b.arrangement());
    let dir = tempfile::tempdir().unwrap();
    back.save(dir.path()).unwrap();
    let loaded = Arrangement::load(dir.path()).unwrap();
    assert_eq!(loaded, back);
    let b2 = t.fx.builder();
    b2.set_arrangement(loaded);
    let sc2 = b2.build_root().unwrap();
    assert_eq!(&sc2.item_rect(&g.id).unwrap()[..2], &to);
    assert_eq!(sc2.groups().len(), 2);
    // a version 1 file (no groups) still loads; an instance named `groups` is a position
    let v1 = r#"{"version": 1, "modules": {"m": {"groups": [1, 2], "u": [3, 4]}}}"#;
    let a = Arrangement::from_json(v1).unwrap();
    assert_eq!(a.positions("m").unwrap()["groups"], [1.0, 2.0]);
    assert!(a.group_prefs("m").is_none());
    assert!(a.to_json().contains("\"version\": 1"));
    let bad = r#"{"version": 2, "modules": {"m": {"groups": 5}}}"#;
    assert!(Arrangement::from_json(bad).is_err());
}

#[test]
fn an_expanded_group_moves_as_a_whole() {
    let t = tb();
    let b = t.fx.builder();
    let id = b.build_root().unwrap().groups()[0].id.clone();
    b.set_group_expanded(TOP, &id, true);
    let sc = b.build_root().unwrap();
    let g = &sc.groups()[0];
    let frame = g.rect.unwrap();
    assert_eq!(sc.drag_key(g.box_id.unwrap()), Some(id.as_str()));
    let m0 = rect_of(&sc, sc.ids.inst_id(t.csr[0]).unwrap());
    let to = [frame[0] + 200.0, frame[1] + 900.0];
    b.set_position(TOP, &id, to);
    let sc = b.build_root().unwrap();
    let g = &sc.groups()[0];
    let f2 = g.rect.unwrap();
    assert!(
        (f2[0] - to[0]).abs() < 0.5 && (f2[1] - to[1]).abs() < 0.5,
        "{f2:?}"
    );
    let m1 = rect_of(&sc, sc.ids.inst_id(t.csr[0]).unwrap());
    assert!((m1[0] - m0[0] - 200.0).abs() < 0.5 && (m1[1] - m0[1] - 900.0).abs() < 0.5);
}

#[test]
fn group_state_is_part_of_the_layout_cache_key() {
    let t = tb();
    let b = t.fx.builder();
    let id = b.build_root().unwrap().groups()[0].id.clone();
    b.build_root().unwrap();
    assert_eq!(b.stats().layouts_computed, 1);
    b.toggle_group(TOP, &id);
    b.build_root().unwrap();
    b.toggle_group(TOP, &id);
    b.build_root().unwrap();
    assert_eq!(b.stats().layouts_computed, 2, "collapsed layout reused");
    let mut e = GroupExpansion::new();
    e.entry(TOP.to_string()).or_default().insert(id.clone());
    b.set_expanded_groups(e.clone());
    assert_eq!(b.expanded_groups(), e);
    assert!(b.build_root().unwrap().groups()[0].expanded);
}

// ---- T51d: compact members, member pins on same-named ports, readable zoom ----------------

#[test]
fn expanded_members_are_compact_cards_with_their_wired_pins_only() {
    let t = tb();
    let b = t.fx.builder();
    let id = b.build_root().unwrap().groups()[0].id.clone();
    b.set_group_expanded(TOP, &id, true);
    let sc = b.build_root().unwrap();
    for (k, i) in t.csr.iter().enumerate() {
        let mid = sc.ids.inst_id(*i).unwrap();
        let r = rect_of(&sc, mid);
        // title = the varying part; the full name stays the box name (hover, info)
        let texts: Vec<&str> = sc
            .render_scene
            .text_runs
            .iter()
            .filter(|q| q.id == mid.0)
            .map(|q| q.text.as_str())
            .collect();
        let short = k.to_string();
        assert!(texts.contains(&short.as_str()), "{k}: {texts:?}");
        assert!(
            !texts.contains(&"uvma_rvfi_csr_if"),
            "definition is in the frame header"
        );
        assert_eq!(
            sc.render_scene.items[mid.0 as usize].name,
            format!("rvfi_csr_{k}_if")
        );
        assert_eq!(sc.info(mid).unwrap().name, format!("rvfi_csr_{k}_if"));
        // wired pins only: rdata (+ data for the first 5), the rest summarised
        let pins = (0..sc.ids.len() as u32)
            .map(Id)
            .filter(|p| {
                sc.render_scene.items[p.0 as usize].kind == rtlv_render::scene::ItemKind::Port
            })
            .filter(|p| {
                sc.render_scene.rects.iter().any(|q| {
                    q.id == p.0
                        && q.style == rtlv_render::scene::style::PORT
                        && q.rect[0] + q.rect[2] * 0.5 >= r[0] - 1.0
                        && q.rect[0] + q.rect[2] * 0.5 <= r[0] + r[2] + 1.0
                        && q.rect[1] >= r[1]
                        && q.rect[1] <= r[1] + r[3]
                })
            })
            .count();
        let want = if k < 5 { 2 } else { 1 };
        assert_eq!(pins, want, "member {k}");
        assert!(
            r[3] <= 30.0 + 6.0 + want as f32 * 23.0 + 8.0 + 0.5,
            "{k}: h {}",
            r[3]
        );
        assert!(r[2] <= 200.0, "{k}: w {}", r[2]);
    }
    // grid gaps about a quarter of a card
    let a = rect_of(&sc, sc.ids.inst_id(t.csr[0]).unwrap());
    let b1 = rect_of(&sc, sc.ids.inst_id(t.csr[1]).unwrap());
    let gap = b1[0] - (a[0] + a[2]);
    assert!(gap > 0.0 && gap <= a[2] * 0.6, "gap {gap} card {}", a[2]);
    // the frame header names the definition
    let fid = sc.groups()[0].box_id.unwrap();
    assert!(
        sc.render_scene
            .text_runs
            .iter()
            .any(|q| q.id == fid.0 && q.text == "\u{d7}110 uvma_rvfi_csr_if")
    );
}

#[test]
fn readable_zoom_counts_member_titles() {
    let t = tb();
    let b = t.fx.builder();
    let collapsed = b.build_root().unwrap();
    let id = collapsed.groups()[0].id.clone();
    b.set_group_expanded(TOP, &id, true);
    let sc = b.build_root().unwrap();
    let z = sc.legible_zoom();
    assert!(z > collapsed.legible_zoom() && z >= 0.3, "{z}");
    // at that zoom every member's far title is at least 8.4 px
    for i in &t.csr {
        let mid = sc.ids.inst_id(*i).unwrap();
        let far = sc
            .render_scene
            .text_runs
            .iter()
            .find_map(|q| (q.id == mid.0).then_some(q.far).flatten())
            .expect("far title");
        assert!(far.size * z >= 8.39, "{} px", far.size * z);
    }
}

#[test]
fn a_member_named_like_a_port_is_that_port() {
    let mut i = M::new("bus_if");
    i.port("clk", PortDir::Input, 1);
    i.port("data", PortDir::Input, 8);
    i.net("req", 1);
    let iface = i.build(true);
    let mut d = M::new("dut");
    d.port("data_o", PortDir::Output, 8);
    d.port("req_i", PortDir::Input, 1);
    let dut_db = d.build(true);
    let mut m = M::new("tb_top");
    let clk = m.net("clk", 1);
    let bus = m.inst("u_if", &iface);
    let dut = m.inst("u_dut", &dut_db);
    m.wire(bus, 0, clk, 1);
    let (t1, t8) = (m.b.scalar(1, false), m.b.scalar(8, false));
    let loc = m.b.loc("m.sv", 60, 3);
    let data = m.b.add_iface_member_net(bus, "data", t8, loc);
    let req = m.b.add_iface_member_net(bus, "req", t1, loc);
    let mclk = m.b.add_iface_member_net(bus, "clk", t1, loc);
    m.wire(dut, 0, data, 8);
    m.wire(dut, 1, req, 1);
    let _ = mclk;
    let top = m.build(true);
    let fx = Fx::new(&[&iface, &dut_db, &top]);
    let sc = fx.builder().build_root().unwrap();
    let r = rect_of(&sc, sc.ids.inst_id(bus).unwrap());
    let mut names: Vec<String> = (0..sc.ids.len() as u32)
        .map(Id)
        .filter(|p| sc.render_scene.items[p.0 as usize].kind == rtlv_render::scene::ItemKind::Port)
        .filter(|p| {
            sc.render_scene.text_runs.iter().any(|q| {
                q.id == p.0
                    && q.pos[0] >= r[0]
                    && q.pos[0] <= r[0] + r[2]
                    && q.pos[1] >= r[1]
                    && q.pos[1] <= r[1] + r[3]
            })
        })
        .map(|p| sc.render_scene.items[p.0 as usize].name.clone())
        .collect();
    names.sort();
    let mut dedup = names.clone();
    dedup.dedup();
    assert_eq!(names, dedup, "one row per name");
    assert!(names.contains(&"data".to_string()) && names.contains(&"req".to_string()));
    // the member wire ends on the real port, which its trace lights
    let port = sc.ids.port_id(Some(bus), PortId(1)).unwrap();
    assert!(sc.ids.net_ids(data).contains(&port));
    let hl = sc
        .trace(sc.ids.port_id(Some(dut), PortId(0)).unwrap())
        .unwrap();
    assert!(hl.contains(port));
}
