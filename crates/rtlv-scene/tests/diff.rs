//! T18: change sets between two versions of a module, and their place in the new scene.
//! Databases are built with the `rtlv-db` builder; the last test uses slang and skips without.
use std::collections::BTreeSet;
use std::sync::Arc;

use rtlv_db::*;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};
use rtlv_heur::builtin_presets;
use rtlv_render::Id;
use rtlv_scene::*;

use PortDir::{Input, Output};

/// `(port, net)`; an empty net leaves the port open.
type Conns = Vec<(String, String)>;

/// A module described by names; `rev` builds every table backwards.
#[derive(Clone, Default)]
struct M {
    name: &'static str,
    ports: Vec<(String, PortDir, u32)>,
    nets: Vec<(String, u32)>,
    /// (name, definition, connections)
    insts: Vec<(String, &'static str, Conns)>,
    assigns: Vec<(String, String)>,
    params: Vec<(String, String)>,
}

impl M {
    fn new(name: &'static str) -> M {
        M {
            name,
            ..Default::default()
        }
    }
    fn port(mut self, n: &str, d: PortDir, w: u32) -> M {
        self.ports.push((n.into(), d, w));
        self
    }
    fn net(mut self, n: &str, w: u32) -> M {
        self.nets.push((n.into(), w));
        self
    }
    fn inst(mut self, n: &str, def: &'static str, c: &[(&str, &str)]) -> M {
        let c = c.iter().map(|(a, b)| (a.to_string(), b.to_string()));
        self.insts.push((n.into(), def, c.collect()));
        self
    }
    fn assign(mut self, dst: &str, src: &str) -> M {
        self.assigns.push((dst.into(), src.into()));
        self
    }
    fn param(mut self, n: &str, v: &str) -> M {
        self.params.push((n.into(), v.into()));
        self
    }

    /// `known`: already built children; other definitions are unresolved.
    fn build(&self, known: &[ModuleDb], rev: bool) -> ModuleDb {
        fn order<T: Clone>(v: &[T], rev: bool) -> Vec<T> {
            let mut v = v.to_vec();
            if rev {
                v.reverse();
            }
            v
        }
        let mut b = ModuleDbBuilder::new(self.name);
        b.set_source_hash(hash_source(
            format!(
                "{}{rev}{:?}{:?}{:?}{:?}",
                self.name, self.ports, self.nets, self.assigns, self.params
            )
            .as_bytes(),
        ));
        if rev {
            b.scalar(77, true); // shift the type ids
        }
        let bit = b.scalar(1, false);
        for (n, v) in order(&self.params, rev) {
            b.add_param(&n, ParamKind::Param, bit, &v, true);
        }
        let mut ids = std::collections::HashMap::new();
        let all = order(&self.ports, rev)
            .into_iter()
            .map(|(n, d, w)| (n, Some(d), w))
            .chain(
                order(&self.nets, rev)
                    .into_iter()
                    .map(|(n, w)| (n, None, w)),
            );
        for (n, dir, w) in all {
            let t = b.scalar(w, false);
            let kind = if dir.is_some() {
                NetKind::Port
            } else {
                NetKind::Wire
            };
            let net = b.add_net(&n, t, w, kind, Loc::NONE);
            if let Some(d) = dir {
                b.add_port(&n, d, t, net, Loc::NONE);
            }
            ids.insert(n, (net, w));
        }
        let whole = |n: &str| {
            let (net, w) = ids[n];
            NetSlice {
                net,
                msb: w - 1,
                lsb: 0,
            }
        };
        for (name, def, conns) in order(&self.insts, rev) {
            let child = known.iter().find(|m| m.def_name() == def);
            let cref = match child {
                Some(m) => ChildRef::Resolved {
                    key: m.key(),
                    interface_hash: m.interface_hash(),
                },
                None => ChildRef::Unresolved {
                    def_name: b.intern(def),
                },
            };
            let i = b.add_instance(&name, cref, &[], "", Loc::NONE);
            for (port, net) in order(&conns, rev) {
                let slices: Vec<NetSlice> =
                    (!net.is_empty()).then(|| whole(&net)).into_iter().collect();
                match child {
                    Some(m) => {
                        let p = m
                            .ports
                            .iter()
                            .position(|p| m.string(p.name) == port)
                            .unwrap_or_else(|| panic!("{def} has no port {port}"));
                        b.connect(i, PortId(p as u32), &slices);
                    }
                    None => b.connect_unresolved(i, &port, None, &slices),
                }
            }
        }
        for (k, (dst, src)) in order(&self.assigns, rev).into_iter().enumerate() {
            let (s, d) = (whole(&src), whole(&dst));
            b.add_driver(d.net, DriverKind::Assign, k as u32, d.msb, 0);
            b.add_flow(&[s], &[d], FlowKind::Assign, k as u32);
        }
        b.build()
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    design: Arc<Design>,
}

impl Fx {
    /// Modules in dependency order; the last one is the root.
    fn new(mods: &[M]) -> Fx {
        Fx::build(mods, false)
    }
    fn build(mods: &[M], rev: bool) -> Fx {
        let mut built: Vec<ModuleDb> = Vec::new();
        for m in mods {
            let db = m.build(&built, rev);
            built.push(db);
        }
        let dir = tempfile::tempdir().unwrap();
        for m in &built {
            m.write_to(module_file(dir.path(), &m.key())).unwrap();
        }
        let top = built.last().unwrap();
        let index = dir.path().join("index.json");
        DesignIndex::new("test", &[(top.def_name(), top.key())])
            .write_to(&index)
            .unwrap();
        let design = Arc::new(Design::open(&index).unwrap());
        Fx { _dir: dir, design }
    }
    fn builder(&self) -> SceneBuilder {
        SceneBuilder::new(
            self.design.clone(),
            builtin_presets(),
            SceneOptions::default(),
        )
    }
}

fn path(insts: &[&str]) -> NamePath {
    NamePath {
        root: "top".into(),
        insts: insts.iter().map(|s| s.to_string()).collect(),
    }
}

fn diff_at(old: &Fx, new: &Fx, p: &NamePath) -> (ModuleChanges, ModuleScene, SceneChanges) {
    let c = diff_module(&old.design, &new.design, p, &SceneOptions::default()).unwrap();
    let hier = p.find(&new.design).unwrap().unwrap();
    let sc = new.builder().build_scene(&hier).unwrap();
    let m = sc.mark_changes(&c).unwrap();
    check(&sc, &m);
    (c, sc, m)
}

fn diff(old: &[M], new: &[M]) -> (ModuleChanges, ModuleScene, SceneChanges) {
    diff_at(&Fx::new(old), &Fx::new(new), &path(&[]))
}

/// Lists are sorted, disjoint, valid, and inside the bounds (rails aside).
fn check(sc: &ModuleScene, m: &SceneChanges) {
    let mut seen = BTreeSet::new();
    for list in [&m.added, &m.changed, &m.endpoints] {
        assert!(list.windows(2).all(|w| w[0] < w[1]));
        for &id in list {
            assert!(sc.ids.get(id).is_some());
            assert!(seen.insert(id), "{id:?} listed twice");
        }
    }
    if let Some([x, y, w, h]) = m.bounds {
        for r in &sc.render_scene.rects {
            let rail = matches!(sc.ids.get(Id(r.id)), Some(IdTarget::Net { rail: true, .. }));
            if !rail && seen.contains(&Id(r.id)) {
                let [a, b, c, d] = r.rect;
                assert!(a >= x - 0.1 && b >= y - 0.1, "{:?}", m.bounds);
                assert!(a + c <= x + w + 0.1 && b + d <= y + h + 0.1);
            }
        }
    }
}

/// Short description of an id.
fn show(sc: &ModuleScene, id: Id) -> String {
    let name = &sc.render_scene.items[id.0 as usize].name;
    let owner = |i: &Option<InstId>| match i {
        Some(i) => sc
            .info(sc.ids.inst_id(*i).unwrap())
            .map(|n| n.name)
            .unwrap(),
        None => "<top>".into(),
    };
    match sc.ids.get(id).unwrap() {
        IdTarget::Module { .. } => format!("box {name}"),
        IdTarget::Port { inst, .. } => format!("pin {}.{name}", owner(inst)),
        IdTarget::GhostPort { name, .. } => format!("ghost {name}"),
        IdTarget::Bundle { inst, key, .. } => format!("bundle {}.{key}", owner(inst)),
        IdTarget::Edge { group: _ } => format!("thick {name}"),
        IdTarget::Net { rail: true, .. } => format!("rail {name}"),
        IdTarget::Net { .. } => format!("net {name}"),
        IdTarget::Group { .. } => format!("group {name}"),
        IdTarget::None => "none".into(),
    }
}

fn shown(sc: &ModuleScene, ids: &[Id]) -> BTreeSet<String> {
    ids.iter().map(|&i| show(sc, i)).collect()
}

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn names(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

fn pins(v: &[PinRef]) -> Vec<String> {
    v.iter().map(|p| format!("{}.{}", p.inst, p.port)).collect()
}

fn buf() -> M {
    M::new("buf").port("a", Input, 1).port("y", Output, 1)
}

/// `din -> u1 -> n1 -> u2 -> dout`
fn chain() -> M {
    M::new("top")
        .port("din", Input, 1)
        .port("dout", Output, 1)
        .net("n1", 1)
        .inst("u1", "buf", &[("a", "din"), ("y", "n1")])
        .inst("u2", "buf", &[("a", "n1"), ("y", "dout")])
}

#[test]
fn results_are_plain_send_data() {
    fn plain<T: Send + Sync + Clone + 'static>() {}
    plain::<ModuleChanges>();
    plain::<SceneChanges>();
    plain::<NamePath>();
}

#[test]
fn identical_modules_give_nothing() {
    let (c, _, m) = diff(&[buf(), chain()], &[buf(), chain()]);
    assert!(c.is_empty() && !c.mostly_new && !c.whole_new, "{c:?}");
    assert_eq!(c.new_items(), 0);
    assert!(m.added.is_empty() && m.changed.is_empty() && m.endpoints.is_empty());
    assert_eq!(m.bounds, None);
}

/// Everything the diff looks at, with several instances, a rail, logic and an unresolved child.
fn rich() -> Vec<M> {
    let ff = M::new("ff")
        .port("clk", Input, 1)
        .port("d", Input, 8)
        .port("q", Output, 8)
        .param("W", "8")
        .param("D", "2");
    let mut top = M::new("top")
        .port("clk", Input, 1)
        .port("din", Input, 8)
        .port("other", Input, 1)
        .port("dout", Output, 8)
        .port("y", Output, 1)
        .net("n0", 8)
        .net("n1", 8)
        .net("n2", 8)
        .net("t", 1)
        .assign("y", "t")
        .assign("t", "other")
        .inst("x", "ghost", &[("p", "n2"), ("r", "t")]);
    for (i, (d, q)) in [("din", "n0"), ("n0", "n1"), ("n1", "n2"), ("n2", "dout")]
        .into_iter()
        .enumerate()
    {
        top = top.inst(
            &format!("f{i}"),
            "ff",
            &[("clk", "clk"), ("d", d), ("q", q)],
        );
    }
    vec![ff, top]
}

#[test]
fn reordered_ids_give_an_empty_diff() {
    let old = Fx::new(&rich());
    let new = Fx::build(&rich(), true);
    assert_ne!(old.design.roots()[0].1, new.design.roots()[0].1);
    for (a, b) in [(&old, &new), (&new, &old)] {
        let (c, _, m) = diff_at(a, b, &path(&[]));
        assert!(c.is_empty(), "{c:?}");
        assert_eq!(m.bounds, None);
    }
    let (c, _, _) = diff_at(&old, &new, &path(&["f1"]));
    assert!(c.is_empty(), "{c:?}");
}

#[test]
fn same_input_same_result_whatever_the_ids() {
    let mut after = rich();
    after[1] = after[1]
        .clone()
        .net("n3", 8)
        .inst("f9", "ff", &[("clk", "clk"), ("d", "n2"), ("q", "n3")])
        .port("extra", Output, 8)
        .assign("extra", "n3");
    let old = Fx::new(&rich());
    let new = Fx::new(&after);
    let (c1, _, m1) = diff_at(&old, &new, &path(&[]));
    let (c2, _, m2) = diff_at(&old, &new, &path(&[]));
    assert_eq!(c1, c2);
    assert_eq!(m1, m2);
    let (c3, sc3, m3) = diff_at(&Fx::build(&rich(), true), &new, &path(&[]));
    assert_eq!(
        (
            &c1.ports,
            &c1.instances,
            &c1.nets,
            &c1.connections,
            &c1.logic
        ),
        (
            &c3.ports,
            &c3.instances,
            &c3.nets,
            &c3.connections,
            &c3.logic
        )
    );
    assert_eq!(shown(&sc3, &m3.added), shown(&sc3, &m1.added));
    assert_eq!(names(&c1.instances.added), ["f9"]);
}

#[test]
fn added_removed_and_changed_ports() {
    let old = chain().port("gone", Input, 1).port("wide", Input, 4);
    let new = chain().port("wide", Input, 8).port("fresh", Output, 2);
    let (c, sc, m) = diff(&[buf(), old], &[buf(), new]);
    assert_eq!(names(&c.ports.added), ["fresh"]);
    assert_eq!(names(&c.ports.removed), ["gone"]);
    assert_eq!(names(&c.ports.changed), ["wide"]);
    assert_eq!(shown(&sc, &m.added), set(&["pin <top>.fresh"]));
    assert_eq!(shown(&sc, &m.changed), set(&["pin <top>.wide"]));
    assert_eq!(m.new_items, 1);
    assert_eq!(m.removed_counts.ports, 1);
    assert!(!m.mostly_new);
}

#[test]
fn added_instance_with_its_wires_and_endpoints() {
    let new = chain()
        .port("d2", Output, 1)
        .inst("u3", "buf", &[("a", "n1"), ("y", "d2")]);
    let (c, sc, m) = diff(&[buf(), chain()], &[buf(), new]);
    assert_eq!(names(&c.instances.added), ["u3"]);
    assert_eq!(pins(&c.connections.added), ["u3.a", "u3.y"]);
    assert_eq!(
        shown(&sc, &m.added),
        set(&[
            "box u3",
            "pin u3.a",
            "pin u3.y",
            "pin <top>.d2",
            "net n1",
            "net d2"
        ])
    );
    assert!(m.changed.is_empty(), "{:?}", shown(&sc, &m.changed));
    // the other end of the new wire, and its box; the untouched wire u1 -> u2 is not listed
    assert_eq!(shown(&sc, &m.endpoints), set(&["box u1", "pin u1.y"]));
    // a port and an instance; the connections come with the instance
    assert_eq!(m.new_items, 2);
    let u3 = sc
        .render_scene
        .modules
        .iter()
        .find(|b| b.name == "u3")
        .unwrap()
        .rect;
    let [x, y, w, h] = m.bounds.unwrap();
    assert!(x <= u3[0] && y <= u3[1] && x + w >= u3[0] + u3[2] && y + h >= u3[1] + u3[3]);
}

#[test]
fn removed_instance_has_counts_only() {
    let new = M::new("top")
        .port("din", Input, 1)
        .port("dout", Output, 1)
        .net("n1", 1)
        .inst("u1", "buf", &[("a", "din"), ("y", "n1")]);
    let (c, sc, m) = diff(&[buf(), chain()], &[buf(), new]);
    assert_eq!(names(&c.instances.removed), ["u2"]);
    assert_eq!(pins(&c.connections.removed), ["u2.a", "u2.y"]);
    assert_eq!(m.removed_counts.instances, 1);
    assert_eq!((m.new_items, m.added.len()), (0, 0));
    assert!(m.changed.is_empty(), "{:?}", shown(&sc, &m.changed));
}

#[test]
fn changed_instances_but_not_for_child_internals() {
    // the child's inside changes: nothing in the parent
    let inner = buf().net("tmp", 1).assign("tmp", "a").assign("y", "tmp");
    let (c, _, _) = diff(&[buf(), chain()], &[inner, chain()]);
    assert!(c.is_empty(), "{c:?}");
    // a child parameter override
    let (c, sc, m) = diff(
        &[buf().param("W", "1"), chain()],
        &[buf().param("W", "2"), chain()],
    );
    assert_eq!(names(&c.instances.changed), ["u1", "u2"]);
    assert_eq!(shown(&sc, &m.changed), set(&["box u1", "box u2"]));
    // another definition
    let other = M::new("inv").port("a", Input, 1).port("y", Output, 1);
    let mut swapped = chain();
    swapped.insts[1].1 = "inv";
    let (c, sc, m) = diff(&[buf(), chain()], &[buf(), other, swapped]);
    assert_eq!(names(&c.instances.changed), ["u2"]);
    assert!(shown(&sc, &m.changed).contains("box u2"));
    assert!(c.connections.is_empty());
}

#[test]
fn new_child_port_marks_the_pin() {
    let wider = buf().port("en", Input, 1);
    let (c, sc, m) = diff(&[buf(), chain()], &[wider, chain()]);
    assert_eq!(pins(&c.child_ports.added), ["u1.en", "u2.en"]);
    assert_eq!(names(&c.instances.changed), ["u1", "u2"]);
    assert_eq!(shown(&sc, &m.added), set(&["pin u1.en", "pin u2.en"]));
    assert_eq!(shown(&sc, &m.changed), set(&["box u1", "box u2"]));
}

#[test]
fn net_changes() {
    let old = chain().net("dead", 1).net("w", 4);
    let new = chain().net("born", 1).net("w", 5);
    let (c, _, m) = diff(&[buf(), old], &[buf(), new]);
    assert_eq!(names(&c.nets.added), ["born"]);
    assert_eq!(names(&c.nets.removed), ["dead"]);
    assert_eq!(names(&c.nets.changed), ["w"]);
    assert_eq!(m.new_items, 1);
    assert_eq!(m.bounds, None);
    // renaming a used net changes the connections but adds no wire
    let mut renamed = chain();
    renamed.nets[0].0 = "m1".into();
    for i in &mut renamed.insts {
        for c in &mut i.2 {
            if c.1 == "n1" {
                c.1 = "m1".into();
            }
        }
    }
    let (c, sc, m) = diff(&[buf(), chain()], &[buf(), renamed]);
    assert_eq!(pins(&c.connections.changed), ["u1.y", "u2.a"]);
    assert!(m.added.is_empty(), "{:?}", shown(&sc, &m.added));
    assert_eq!(
        shown(&sc, &m.changed),
        set(&["net m1", "pin u1.y", "pin u2.a"])
    );
}

fn sinks(nets: [&str; 2]) -> M {
    M::new("top")
        .port("din", Input, 1)
        .port("other", Input, 1)
        .net("n1", 1)
        .inst("u1", "buf", &[("a", "din"), ("y", "n1")])
        .inst("u2", "buf", &[("a", nets[0])])
        .inst(
            "u3",
            "buf",
            &if nets[1].is_empty() {
                vec![]
            } else {
                vec![("a", nets[1])]
            },
        )
}

#[test]
fn new_connection_on_an_existing_net_is_added() {
    let (c, sc, m) = diff(&[buf(), sinks(["n1", ""])], &[buf(), sinks(["n1", "n1"])]);
    assert!(c.nets.is_empty() && c.instances.is_empty());
    assert_eq!(pins(&c.connections.added), ["u3.a"]);
    assert_eq!(shown(&sc, &m.added), set(&["net n1", "pin u3.a"]));
    assert_eq!(m.added.len(), 2, "only the wire to u3, not the one to u2");
    assert_eq!(
        shown(&sc, &m.endpoints),
        set(&["box u1", "pin u1.y", "box u3"])
    );
    assert_eq!(m.new_items, 1);
}

#[test]
fn removed_and_rewired_connections() {
    let (c, sc, m) = diff(&[buf(), sinks(["n1", "n1"])], &[buf(), sinks(["n1", ""])]);
    assert_eq!(pins(&c.connections.removed), ["u3.a"]);
    assert!(m.added.is_empty());
    assert_eq!(shown(&sc, &m.changed), set(&["pin u3.a"]));
    assert_eq!(shown(&sc, &m.endpoints), set(&["box u3"]));

    let (c, sc, m) = diff(
        &[buf(), sinks(["n1", "n1"])],
        &[buf(), sinks(["n1", "other"])],
    );
    assert_eq!(pins(&c.connections.changed), ["u3.a"]);
    assert_eq!(shown(&sc, &m.added), set(&["net other"]));
    assert!(shown(&sc, &m.changed).contains("pin u3.a"));
    assert!(shown(&sc, &m.endpoints).contains("pin <top>.other"));
}

#[test]
fn a_new_assign_adds_the_wire_it_makes() {
    let base = M::new("top")
        .port("din", Input, 1)
        .net("n1", 1)
        .net("n2", 1)
        .inst("u1", "buf", &[("a", "din"), ("y", "n1")])
        .inst("u2", "buf", &[("a", "n2")]);
    let (c, sc, m) = diff(&[buf(), base.clone()], &[buf(), base.assign("n2", "n1")]);
    assert!(c.connections.is_empty() && c.nets.is_empty());
    assert_eq!(c.logic.added.len(), 1);
    assert_eq!(m.new_items, 1);
    assert_eq!(m.added.len(), 1, "{:?}", shown(&sc, &m.added));
    assert!(shown(&sc, &m.endpoints).contains("pin u2.a"));
    assert!(shown(&sc, &m.endpoints).contains("pin u1.y"));
}

#[test]
fn logic_stubs_follow_their_pin() {
    // two sources make `y` real logic rather than an alias: a stub, no wire
    let base = M::new("top")
        .port("a", Input, 4)
        .port("b", Input, 4)
        .net("y", 8)
        .inst("u1", "buf", &[]);
    let one = base.clone().assign("y", "a");
    let two = one.clone().assign("y", "b");
    let (c, sc, m) = diff(&[buf(), one], &[buf(), two.clone()]);
    assert_eq!(c.logic.added.len(), 1);
    let touched = shown(&sc, &m.changed);
    assert!(touched.contains("net \u{192} \u{2192} y"), "{touched:?}");
    // a new input feeding logic: pin and stub are new
    let more = two.clone().port("c", Input, 4).assign("y", "c");
    let (_, sc, m) = diff(&[buf(), two], &[buf(), more]);
    let new = shown(&sc, &m.added);
    assert_eq!(new, set(&["pin <top>.c", "net \u{192} \u{2192} y"]));
}

/// `n` one-bit ports named `p<k>`.
fn many(name: &'static str, dir: PortDir, n: usize) -> M {
    (0..n).fold(M::new(name), |m, k| m.port(&format!("p{k}"), dir, 1))
}

/// `a: src` drives the first `wires` inputs of `b: dst`.
fn dense(wires: usize) -> Vec<M> {
    let mut top = M::new("top");
    for k in 0..wires {
        top = top.net(&format!("n{k}"), 1);
    }
    let names: Vec<(String, String)> = (0..wires)
        .map(|k| (format!("p{k}"), format!("n{k}")))
        .collect();
    let c: Vec<(&str, &str)> = names
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let top = top.inst("a", "src", &c).inst("b", "dst", &c);
    vec![many("src", Output, 12), many("dst", Input, 12), top]
}

#[test]
fn merged_wires_and_their_connectors() {
    // seven -> eight signals inside an existing "N signals" wire
    let (c, sc, m) = diff(&dense(7), &dense(8));
    assert_eq!(c.connections.added.len(), 2);
    let changed = shown(&sc, &m.changed);
    assert!(
        changed.iter().any(|s| s.starts_with("thick ")),
        "{changed:?}"
    );
    assert!(changed.contains("bundle a.dense:a|b"), "{changed:?}");
    assert!(changed.contains("bundle b.dense:a|b"), "{changed:?}");
    assert!(shown(&sc, &m.endpoints).is_superset(&set(&["box a", "box b"])));
    // all wires new: the merged wire itself is added
    let (_, sc, m) = diff(&dense(0), &dense(8));
    let added = shown(&sc, &m.added);
    assert!(added.iter().any(|s| s.starts_with("thick ")), "{added:?}");
    assert!(added.contains("bundle b.dense:a|b"), "{added:?}");
}

#[test]
fn merged_connector_of_an_unresolved_child() {
    let ghost = |n: usize| {
        let mut v = dense(n);
        v.remove(1); // `dst` stays unknown
        v
    };
    let (_, sc, m) = diff(&ghost(0), &ghost(8));
    let added = shown(&sc, &m.added);
    assert!(added.iter().any(|s| s.starts_with("thick ")), "{added:?}");
    assert!(added.contains("bundle b.dense:a|b"), "{added:?}");
    let (c, sc, m) = diff(&ghost(7), &ghost(8));
    assert_eq!(c.connections.added.len(), 2);
    let changed = shown(&sc, &m.changed);
    assert!(changed.contains("bundle b.dense:a|b"), "{changed:?}");
}

#[test]
fn ghost_pins_of_unresolved_children() {
    let top = |c: &[(&str, &str)]| {
        M::new("top")
            .port("i", Input, 1)
            .port("j", Input, 1)
            .inst("x", "nowhere", c)
    };
    let (c, sc, m) = diff(&[top(&[("p", "i")])], &[top(&[("p", "i"), ("q", "j")])]);
    assert_eq!(pins(&c.connections.added), ["x.q"]);
    let added = shown(&sc, &m.added);
    assert!(
        added.contains("ghost q") && added.contains("net j"),
        "{added:?}"
    );
    assert!(!added.contains("ghost p"));
}

#[test]
fn grouped_boundary_tags() {
    let top = |n: usize| many("top", Input, n);
    let (c, sc, m) = diff(&[top(8)], &[top(9)]);
    assert_eq!(names(&c.ports.added), ["p8"]);
    assert_eq!(
        shown(&sc, &m.changed),
        set(&["bundle <top>.dense:<in>|<unwired>"])
    );
    let (_, sc, m) = diff(&[top(0)], &[top(9)]);
    assert_eq!(
        shown(&sc, &m.added),
        set(&["bundle <top>.dense:<in>|<unwired>"])
    );
}

const APB: [(&str, PortDir, u32); 6] = [
    ("psel", Output, 1),
    ("penable", Output, 1),
    ("pwrite", Output, 1),
    ("paddr", Output, 32),
    ("pwdata", Output, 32),
    ("prdata", Input, 32),
];

/// `m: master` and `s: slave` joined by the first `n` APB signals (`with_ready`: also `pready`).
fn apb(n: usize, with_ready: bool) -> Vec<M> {
    let mut sig: Vec<(&str, PortDir, u32)> = APB.to_vec();
    sig.push(("pready", Input, 1));
    let side = |name: &'static str, flip: bool| {
        sig.iter().fold(M::new(name), |m, &(p, d, w)| {
            let d = match (d, flip) {
                (d, false) => d,
                (Output, true) => Input,
                (_, true) => Output,
            };
            m.port(p, d, w)
        })
    };
    let used: Vec<(&str, u32)> = sig
        .iter()
        .enumerate()
        .filter(|(i, s)| *i < n || (with_ready && s.0 == "pready"))
        .map(|(_, s)| (s.0, s.2))
        .collect();
    let top = used.iter().fold(M::new("top"), |m, (p, w)| m.net(p, *w));
    let c: Vec<(&str, &str)> = used.iter().map(|(p, _)| (*p, *p)).collect();
    let top = top.inst("m", "master", &c).inst("s", "slave", &c);
    vec![side("master", false), side("slave", true), top]
}

#[test]
fn collapsed_bundles() {
    let (_, sc, m) = diff(&apb(6, false), &apb(6, true));
    let changed = shown(&sc, &m.changed);
    assert!(
        changed.iter().filter(|s| s.starts_with("bundle ")).count() >= 2,
        "{changed:?} / {:?}",
        shown(&sc, &m.added)
    );
    assert!(
        changed.iter().any(|s| s.starts_with("thick ")),
        "{changed:?}"
    );
    let (_, sc, m) = diff(&apb(0, false), &apb(6, true));
    let added = shown(&sc, &m.added);
    assert!(
        added.iter().filter(|s| s.starts_with("bundle ")).count() >= 2,
        "{added:?}"
    );
    assert!(added.iter().any(|s| s.starts_with("thick ")), "{added:?}");
}

/// `n` flops on the global `clk`.
fn clocked(n: usize, clock: bool) -> Vec<M> {
    let ff = M::new("ff").port("clk", Input, 1).port("d", Input, 1);
    let mut top = M::new("top").port("d", Input, 1);
    if clock {
        top = top.port("clk", Input, 1);
    }
    for i in 0..n {
        let mut c = vec![("d", "d")];
        if clock {
            c.push(("clk", "clk"));
        }
        top = top.inst(&format!("f{i}"), "ff", &c);
    }
    vec![ff, top]
}

#[test]
fn rails() {
    let (_, sc, m) = diff(&clocked(6, true), &clocked(7, true));
    assert_eq!(sc.rails(), [("clk".to_string(), 7)]);
    assert_eq!(shown(&sc, &m.changed), set(&["rail clk"]));
    assert!(shown(&sc, &m.added).contains("box f6"));
    // the legend at the top of the frame does not stretch the bounds
    let legend = sc
        .render_scene
        .rects
        .iter()
        .find(|r| m.changed.contains(&Id(r.id)))
        .unwrap()
        .rect;
    assert!(m.bounds.unwrap()[1] > legend[1] + legend[3]);

    let (_, sc, m) = diff(&clocked(6, false), &clocked(6, true));
    assert_eq!(shown(&sc, &m.added), set(&["rail clk"]));
    assert!(shown(&sc, &m.endpoints).contains("box f0"));
}

#[test]
fn whole_new_modules_are_all_added() {
    let new = Fx::new(&[buf(), chain().inst("sub", "leafy", &[])]);
    let leafy = M::new("leafy").port("z", Input, 1);
    let with = Fx::new(&[buf(), leafy.clone(), chain().inst("sub", "leafy", &[])]);
    // instance missing before, instance unresolved before, other root name before
    let without = Fx::new(&[buf(), chain()]);
    let renamed = {
        let mut t = chain();
        t.name = "old_top";
        Fx::new(&[buf(), t])
    };
    for (old, p) in [
        (&without, path(&["sub"])),
        (&new, path(&["sub"])),
        (&renamed, path(&[])),
    ] {
        let (c, sc, m) = diff_at(old, &with, &p);
        assert!(c.whole_new && c.mostly_new && !c.is_empty(), "{p}");
        assert!(c.ports.changed.is_empty() && c.ports.removed.is_empty());
        let frame = sc.render_scene.modules[sc.render_scene.root()].rect;
        assert_eq!(m.bounds, Some(frame));
        // every item but the focus frame itself
        assert_eq!(m.added.len(), sc.ids.len() - 3);
        assert_eq!(m.added_counts.ports, c.ports.added.len());
        assert!(m.new_items > 0);
    }
}

#[test]
fn mostly_new() {
    let grown = |n: usize| {
        let mut t = chain();
        for i in 0..n {
            t = t.inst(&format!("k{i}"), "buf", &[]);
        }
        t
    };
    // 5 old names (2 ports, 1 internal net, 2 instances)
    let (c, _, _) = diff(&[buf(), chain()], &[buf(), grown(5)]);
    assert!(!c.mostly_new);
    let (c, _, m) = diff(&[buf(), chain()], &[buf(), grown(6)]);
    assert!(c.mostly_new && m.mostly_new && !c.whole_new);
}

#[test]
fn nested_paths_go_by_name() {
    let mid = |extra: bool| {
        let m = M::new("mid")
            .port("i", Input, 1)
            .inst("b", "buf", &[("a", "i")]);
        if extra {
            m.inst("c", "buf", &[("a", "i")])
        } else {
            m
        }
    };
    let top = M::new("top")
        .port("i", Input, 1)
        .inst("u0", "buf", &[("a", "i")])
        .inst("um", "mid", &[("i", "i")]);
    let old = Fx::new(&[buf(), mid(false), top.clone()]);
    let new = Fx::build(&[buf(), mid(true), top], true);
    let p = path(&["um"]);
    let hier = p.find(&new.design).unwrap().unwrap();
    assert_ne!(
        Some(&hier.insts),
        p.find(&old.design).unwrap().map(|h| h.insts).as_ref()
    );
    assert_eq!(NamePath::of(&new.design, &hier).unwrap(), p);
    assert_eq!(p.to_string(), "top.um");
    let (c, sc, m) = diff_at(&old, &new, &p);
    assert_eq!(c.def_name, "mid");
    assert_eq!(names(&c.instances.added), ["c"]);
    assert!(shown(&sc, &m.added).contains("box c"));
    // seen from the top nothing happened
    let (c, _, _) = diff_at(&old, &new, &path(&[]));
    assert!(c.is_empty(), "{c:?}");
    // another module's scene is refused
    let root = new.builder().build_root().unwrap();
    let c = diff_module(&old.design, &new.design, &p, &SceneOptions::default()).unwrap();
    assert!(root.mark_changes(&c).is_none());
}

#[test]
fn a_path_missing_from_the_new_design_is_an_error() {
    let a = Fx::new(&[buf(), chain()]);
    let b = Fx::new(&[chain()]); // `buf` is unresolved
    let o = SceneOptions::default();
    assert!(matches!(
        diff_module(&a.design, &a.design, &path(&["nope"]), &o),
        Err(SceneError::Design(_))
    ));
    assert!(matches!(
        diff_module(&a.design, &b.design, &path(&["u1"]), &o),
        Err(SceneError::Unresolved(_))
    ));
}

#[test]
fn built_from_source() {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return;
    }
    const LEAF: &str = "module leaf(input logic clk, input logic [7:0] d, output logic [7:0] q);\n\
        always_ff @(posedge clk) q <= d;\nendmodule\n";
    const OLD: &str = "module top(input logic clk, input logic [7:0] din, output logic [7:0] dout);\n\
        logic [7:0] a;\n\
        leaf u_a(.clk(clk), .d(din), .q(a));\n\
        leaf u_b(.clk(clk), .d(a), .q(dout));\nendmodule\n";
    // declarations and instances swapped around, nothing else
    const SAME: &str = "module top(input logic [7:0] din, input logic clk, output logic [7:0] dout);\n\
        logic [7:0] a;\n\
        leaf u_b(.q(dout), .clk(clk), .d(a));\n\
        leaf u_a(.q(a), .clk(clk), .d(din));\nendmodule\n";
    const NEW: &str = "module top(input logic clk, input logic [7:0] din, output logic [7:0] dout,\n\
        output logic [7:0] tap);\n\
        logic [7:0] a, b;\n\
        leaf u_a(.clk(clk), .d(din), .q(a));\n\
        leaf u_m(.clk(clk), .d(a), .q(b));\n\
        leaf u_b(.clk(clk), .d(b), .q(dout));\n\
        assign tap = a ^ din;\nendmodule\n";
    let build = |top: &str| {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("d.sv");
        std::fs::write(&file, format!("{LEAF}{top}")).unwrap();
        let out = build_design(
            &SlangConfig {
                files: vec![file],
                top: Some("top".into()),
                ..Default::default()
            },
            &dir.path().join("db"),
        )
        .expect("build_design");
        let design = Arc::new(Design::open(&out.index_path).unwrap());
        Fx { _dir: dir, design }
    };
    let (old, same, new) = (build(OLD), build(SAME), build(NEW));
    let (c, _, _) = diff_at(&old, &same, &path(&[]));
    assert!(c.is_empty(), "{c:?}");
    let (c, sc, m) = diff_at(&old, &new, &path(&[]));
    assert_eq!(names(&c.ports.added), ["tap"]);
    assert_eq!(names(&c.instances.added), ["u_m"]);
    assert_eq!(names(&c.nets.added), ["b", "tap"]);
    assert_eq!(pins(&c.connections.changed), ["u_b.d"]);
    assert_eq!(c.logic.added.len(), 2, "{:?}", c.logic);
    let added = shown(&sc, &m.added);
    assert!(
        added.contains("box u_m") && added.contains("pin <top>.tap"),
        "{added:?}"
    );
    assert!(added.contains("net b"), "{added:?}");
    assert_eq!(m.new_items, 2);
    // the child did not change
    let (c, _, _) = diff_at(&old, &new, &path(&["u_b"]));
    assert!(c.is_empty(), "{c:?}");
}
