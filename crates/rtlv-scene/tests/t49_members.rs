//! T49c: interface member pins (ADR-0014). A testbench top connects a DUT's ports to members
//! of sibling interface instances (one of them an array element); the interface boxes get
//! member pins after their real ports and wires run from the DUT pins to them.
mod support;

use rtlv_db::*;
use rtlv_render::Id;
use rtlv_render::scene::{EdgeInst, RectInst, paint, style};
use rtlv_scene::*;
use support::*;

struct Tb {
    fx: Fx,
    dut: InstId,
    bus: InstId,
    arr: InstId,
    req: NetId,
    data: NetId,
}

/// `bus_if(input clk)` with members `req`, `data[7:0]`; `dut(input req_i, output [7:0] data_o)`;
/// top: `bus_if u_if(clk), x_if[0](clk); dut u_dut(.req_i(u_if.req), .data_o(x_if[0].data));`
fn tb() -> Tb {
    let mut i = M::new("bus_if");
    i.port("clk", PortDir::Input, 1);
    i.net("req", 1);
    i.net("data", 8);
    let iface = i.build(true);

    let mut d = M::new("dut");
    d.port("req_i", PortDir::Input, 1);
    d.port("data_o", PortDir::Output, 8);
    let dut_db = d.build(true);

    let mut m = M::new("tb_top");
    let clk = m.net("clk", 1);
    let bus = m.inst("u_if", &iface);
    let loc = m.b.loc("m.sv", 50, 3);
    let arr =
        m.b.add_instance("x_if[0]", child(&iface), &[], "x_if[0]", loc);
    let dut = m.inst("u_dut", &dut_db);
    m.wire(bus, 0, clk, 1);
    m.wire(arr, 0, clk, 1);
    let t1 = m.b.scalar(1, false);
    let t8 = m.b.scalar(8, false);
    let loc = m.b.loc("m.sv", 60, 3);
    let req = m.b.add_iface_member_net(bus, "req", t1, loc);
    let data = m.b.add_iface_member_net(arr, "data", t8, loc);
    m.wire(dut, 0, req, 1);
    m.wire(dut, 1, data, 8);
    let top = m.build(true);
    Tb {
        fx: Fx::new(&[&iface, &dut_db, &top]),
        dut,
        bus,
        arr,
        req,
        data,
    }
}

fn pin_rects(sc: &ModuleScene, id: Id) -> Vec<&RectInst> {
    sc.render_scene
        .rects
        .iter()
        .filter(|r| r.id == id.0 && r.style == style::PORT)
        .collect()
}

fn wire_edges(sc: &ModuleScene, id: Id) -> Vec<&EdgeInst> {
    sc.render_scene
        .edges
        .iter()
        .filter(|e| e.id == id.0)
        .collect()
}

fn centre(r: &RectInst) -> (f32, f32) {
    (r.rect[0] + r.rect[2] * 0.5, r.rect[1] + r.rect[3] * 0.5)
}

/// Some end of some segment of the wire sits on the pin.
fn touches(edges: &[&EdgeInst], pin: &RectInst) -> bool {
    let (x, y) = centre(pin);
    let near = |px: f32, py: f32| (px - x).abs() <= pin.rect[2] && (py - y).abs() <= pin.rect[3];
    edges
        .iter()
        .any(|e| near(e.p[0], e.p[1]) || near(e.p[2], e.p[3]))
}

/// Id of the member pin named `name` on the box of `inst`.
fn member_pin(sc: &ModuleScene, net: NetId, name: &str) -> Id {
    let ids: Vec<Id> = sc
        .ids
        .net_ids(net)
        .iter()
        .copied()
        .filter(|&id| {
            sc.render_scene.items[id.0 as usize].name == name && !pin_rects(sc, id).is_empty()
        })
        .collect();
    assert_eq!(ids.len(), 1, "one member pin `{name}`: {ids:?}");
    ids[0]
}

/// The wire (single-signal edge) of `net`.
fn wire_of(sc: &ModuleScene, net: NetId) -> Id {
    let ids: Vec<Id> = sc
        .ids
        .net_ids(net)
        .iter()
        .copied()
        .filter(|&id| !wire_edges(sc, id).is_empty())
        .collect();
    assert_eq!(ids.len(), 1, "one wire: {ids:?}");
    ids[0]
}

/// Rect of the box drawn for `inst` (its largest rect).
fn box_rect(sc: &ModuleScene, inst: InstId) -> [f32; 4] {
    let id = sc.ids.inst_id(inst).expect("box id");
    sc.render_scene
        .rects
        .iter()
        .filter(|r| r.id == id.0)
        .max_by(|a, b| (a.rect[2] * a.rect[3]).total_cmp(&(b.rect[2] * b.rect[3])))
        .expect("box rect")
        .rect
}

fn on_box_edge(pin: &RectInst, b: [f32; 4]) -> bool {
    let (x, y) = centre(pin);
    let edge = (x - b[0]).abs() < 2.0 || (x - (b[0] + b[2])).abs() < 2.0;
    edge && y > b[1] && y < b[1] + b[3]
}

#[test]
fn member_pins_have_labels_after_real_ports() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_scene(&t.fx.root()).unwrap();
    for (net, name, inst) in [(t.req, "req", t.bus), (t.data, "data", t.arr)] {
        let pin = member_pin(&sc, net, name);
        assert_eq!(
            sc.ids.get(pin),
            Some(&IdTarget::Net { net, rail: false }),
            "member pin stands for the member net"
        );
        let rects = pin_rects(&sc, pin);
        assert!(
            rects.iter().all(|r| on_box_edge(r, box_rect(&sc, inst))),
            "`{name}` pin sits on the edge of its interface box"
        );
        // label in the secondary text colour
        let label = sc
            .render_scene
            .text_runs
            .iter()
            .find(|r| r.id == pin.0 && r.text == name)
            .unwrap_or_else(|| panic!("label `{name}`"));
        assert_eq!(label.color, paint::TEXT_DIM);
    }
    // the real port of each interface is still drawn as its port
    for inst in [t.bus, t.arr] {
        assert!(sc.ids.port_id(Some(inst), PortId(0)).is_some());
    }
}

#[test]
fn wires_join_dut_ports_and_interface_boxes() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_scene(&t.fx.root()).unwrap();
    for (net, name, port) in [(t.req, "req", 0), (t.data, "data", 1)] {
        let wire = wire_of(&sc, net);
        let edges = wire_edges(&sc, wire);
        let dut_pin = sc.ids.port_id(Some(t.dut), PortId(port)).unwrap();
        let member = member_pin(&sc, net, name);
        let dut_rects = pin_rects(&sc, dut_pin);
        let member_rects = pin_rects(&sc, member);
        assert!(
            dut_rects.iter().any(|r| touches(&edges, r)),
            "{name}: dut end"
        );
        assert!(
            member_rects.iter().any(|r| touches(&edges, r)),
            "{name}: interface end"
        );
    }
    // the interface drives req (left of the dut), the dut drives data (right of the dut)
    let dut_box = box_rect(&sc, t.dut);
    let bus_box = box_rect(&sc, t.bus);
    let arr_box = box_rect(&sc, t.arr);
    assert!(bus_box[0] + bus_box[2] <= dut_box[0], "u_if before u_dut");
    assert!(dut_box[0] + dut_box[2] <= arr_box[0], "x_if[0] after u_dut");
}

#[test]
fn trace_and_selection_highlight_member_pins() {
    let t = tb();
    let b = t.fx.builder();
    let sc = b.build_scene(&t.fx.root()).unwrap();
    let member = member_pin(&sc, t.req, "req");
    let wire = wire_of(&sc, t.req);
    let dut_pin = sc.ids.port_id(Some(t.dut), PortId(0)).unwrap();
    for from in [dut_pin, member, wire] {
        let hl = b.trace(&sc, from).unwrap();
        assert!(hl.contains(member), "member pin lit from {from:?}");
        assert!(hl.contains(wire), "wire lit from {from:?}");
        assert!(!hl.contains(member_pin(&sc, t.data, "data")));
    }
    // clicking a member pin describes the member net and what it joins
    let info = b.info(&sc, member).unwrap();
    assert_eq!(info.kind, InfoKind::Net);
    assert_eq!(info.name, "u_if.req");
    assert!(info.members.iter().any(|m| m == "u_dut.req_i"), "{info:?}");
    assert!(info.members.iter().any(|m| m == "u_if.req"), "{info:?}");
}

#[test]
fn member_scene_is_deterministic() {
    let t = tb();
    let a = t.fx.builder().build_scene(&t.fx.root()).unwrap();
    let c = t.fx.builder().build_scene(&t.fx.root()).unwrap();
    assert_eq!(dump(&a), dump(&c));
}

#[test]
fn many_members_merge_like_ports() {
    let mut i = M::new("wide_if");
    for k in 0..8 {
        i.net(&format!("m{k}"), 1);
    }
    let iface = i.build(true);
    let mut d = M::new("sink");
    for k in 0..8 {
        d.port(&format!("i{k}"), PortDir::Input, 1);
    }
    let dut_db = d.build(true);
    let mut m = M::new("tb_wide");
    let bus = m.inst("u_if", &iface);
    let dut = m.inst("u_dut", &dut_db);
    let t1 = m.b.scalar(1, false);
    let loc = m.b.loc("m.sv", 60, 3);
    let mut nets = vec![];
    for k in 0..8 {
        let n = m.b.add_iface_member_net(bus, &format!("m{k}"), t1, loc);
        m.wire(dut, k, n, 1);
        nets.push(n);
    }
    let top = m.build(true);
    let fx = Fx::new(&[&iface, &dut_db, &top]);
    let b = fx.builder();
    let sc = b.build_scene(&fx.root()).unwrap();
    let merged: Vec<_> = sc.bundled_edges();
    assert_eq!(merged.len(), 1, "{merged:?}");
    let key = ExpandKey {
        module: top.key(),
        bundle: "dense:u_if|u_dut".into(),
    };
    b.toggle(&key);
    let sc = b.build_scene(&fx.root()).unwrap();
    assert!(sc.bundled_edges().is_empty());
    for (k, net) in nets.iter().enumerate() {
        member_pin(&sc, *net, &format!("m{k}"));
        wire_of(&sc, *net);
    }
}
