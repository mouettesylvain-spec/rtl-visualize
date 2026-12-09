//! T32: TbDb (schema v5), resolve_testbench, topology dump + overlay (ADR-0013).

use proptest::prelude::*;
use rtlv_db::*;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn data(name: &str) -> String {
    format!("{ROOT}/tests/data/{name}")
}

fn fixture(name: &str) -> String {
    format!("{ROOT}/../../tests/fixtures/uvm_apb/{name}")
}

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

/// The `uvm_apb` fixture as T33 must fill it from slang JSON.
fn apb_tb() -> TbDb {
    let mut b = TbDbBuilder::new();
    let f = "apb_pkg.sv";
    let l = |b: &mut TbDbBuilder, line| b.loc(f, line, 3);
    let uc = "uvm_component";

    let loc = l(&mut b, 32);
    let sqr = b.add_class(
        "apb_sequencer",
        "apb_pkg",
        "",
        &["uvm_sequencer#(apb_item)", uc],
        ComponentKind::Sequencer,
        loc,
    );
    b.add_port(
        sqr,
        "seq_item_export",
        PortFamily::SeqItem,
        PortRole::Export,
        "apb_item",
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
    b.add_port(
        drv,
        "seq_item_port",
        PortFamily::SeqItem,
        PortRole::Port,
        "apb_item",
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
    b.add_port(
        err,
        "seq_item_port",
        PortFamily::SeqItem,
        PortRole::Port,
        "apb_item",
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
    b.add_port(
        mon,
        "ap",
        PortFamily::Analysis,
        PortRole::Port,
        "apb_item",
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
    let loc = l(&mut b, 112);
    b.add_child(
        agent,
        child(
            "mon",
            NameSpec::Literal("mon"),
            "apb_monitor",
            CondSpec::None,
            loc,
        ),
    );
    let loc = l(&mut b, 114);
    b.add_child(
        agent,
        child(
            "sqr",
            NameSpec::Literal("sqr"),
            "apb_sequencer",
            CondSpec::ActiveOnly,
            loc,
        ),
    );
    let loc = l(&mut b, 115);
    b.add_child(
        agent,
        child(
            "drv",
            NameSpec::Literal("drv"),
            "apb_driver",
            CondSpec::ActiveOnly,
            loc,
        ),
    );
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
    b.add_port(
        sb,
        "item_imp",
        PortFamily::Analysis,
        PortRole::Imp,
        "apb_item",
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
                count: Some(2),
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
    let loc = l(&mut b, 158);
    b.add_connection(
        env,
        "master.mon.ap",
        "sb.item_imp",
        CondSpec::None,
        MultSpec::One,
        loc,
    );
    let loc = l(&mut b, 159);
    b.add_connection(
        env,
        "snoop.mon.ap",
        "sb.item_imp",
        CondSpec::None,
        MultSpec::One,
        loc,
    );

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

/// README tree of `base_test` (children sorted by name); `drv` replaced for override_test.
fn expected_tree(drv: &str, declared_note: &str) -> String {
    let d = format!("drv {drv} DRV{declared_note} ports[seq_item_port:SeqItem/Port]");
    let agent = |name: &str, active: bool| {
        let mut s = format!("    {name} apb_agent AGT\n");
        if active {
            s += &format!("      {d}\n");
        }
        s += "      mon apb_monitor MON ports[ap:Analysis/Port]\n";
        if active {
            s += "      sqr apb_sequencer SQR ports[seq_item_export:SeqItem/Export]\n";
        }
        s
    };
    let mut s = String::new();
    s += "  env apb_env ENV\n";
    s += &agent("master", true);
    s += "    sb apb_scoreboard SB ports[item_imp:Analysis/Imp]\n";
    s += &agent("slave_0", true);
    s += &agent("slave_1", true);
    s += &agent("snoop", false);
    s
}

const EXPECTED_EDGES: &str = "\
edge uvm_test_top.env.master.mon.ap -> uvm_test_top.env.sb.item_imp Analysis Forward
edge uvm_test_top.env.snoop.mon.ap -> uvm_test_top.env.sb.item_imp Analysis Forward
edge uvm_test_top.env.master.drv.seq_item_port -> uvm_test_top.env.master.sqr.seq_item_export SeqItem Reverse
edge uvm_test_top.env.slave_0.drv.seq_item_port -> uvm_test_top.env.slave_0.sqr.seq_item_export SeqItem Reverse
edge uvm_test_top.env.slave_1.drv.seq_item_port -> uvm_test_top.env.slave_1.sqr.seq_item_export SeqItem Reverse
";

fn expected_vifs() -> String {
    let mut s = String::new();
    for a in ["master", "slave_0", "slave_1"] {
        for c in ["drv", "mon"] {
            s += &format!("vif uvm_test_top.env.{a}.{c}.vif = tb_top.bus (module)\n");
        }
    }
    s += "vif uvm_test_top.env.snoop.mon.vif = tb_top.bus (module)\n";
    s
}

#[test]
fn apb_base_test_matches_readme() {
    let tb = apb_tb();
    assert_eq!(tb.tests(), vec!["base_test", "override_test"]);
    assert_eq!(tb.default_test(), Some("base_test"));
    let t = resolve_testbench(&tb, "base_test").unwrap();
    let want = format!(
        "test base_test\nuvm_test_top base_test TEST\n{}{}{}",
        expected_tree("apb_driver", ""),
        EXPECTED_EDGES,
        expected_vifs()
    );
    assert_eq!(t.dump(), want);
    assert!(t.issues.is_empty());
    assert!(t.nodes.iter().all(|n| n.status == NodeStatus::Certain));
    let snoop = t.node("uvm_test_top.env.snoop").unwrap();
    assert_eq!(snoop.kind, ComponentKind::Agent);
    assert_eq!(snoop.base_chain, vec!["uvm_agent", "uvm_component"]);
    // edge owners point at the nodes
    let e = &t.edges[0];
    assert_eq!(
        t.nodes[e.port_node.unwrap()].path,
        "uvm_test_top.env.master.mon"
    );
    assert_eq!(
        t.nodes[e.provider_node.unwrap()].path,
        "uvm_test_top.env.sb"
    );
    // parents consistent with pre-order
    for (i, n) in t.nodes.iter().enumerate().skip(1) {
        let p = n.parent.unwrap();
        assert!(p < i);
        assert_eq!(format!("{}.{}", t.nodes[p].path, n.name), n.path);
    }
}

#[test]
fn apb_override_test_matches_readme() {
    let tb = apb_tb();
    let t = resolve_testbench(&tb, "override_test").unwrap();
    let want = format!(
        "test override_test\nuvm_test_top override_test TEST\n{}{}{}",
        expected_tree("apb_err_driver", " (declared apb_driver)"),
        EXPECTED_EDGES,
        expected_vifs()
    );
    assert_eq!(t.dump(), want);
    let d = t.node("uvm_test_top.env.slave_1.drv").unwrap();
    let o = d.override_info.as_ref().unwrap();
    assert_eq!(
        (o.from.as_str(), o.to.as_str(), o.inst_pattern.as_deref()),
        ("apb_driver", "apb_err_driver", None)
    );
    assert_eq!(o.set_by, "uvm_test_top");
    assert_eq!(o.loc.as_ref().unwrap().line, 191);
    assert_eq!(
        resolve_testbench(&tb, "apb_env"),
        Err(ResolveError::UnknownTest("apb_env".into()))
    );
}

#[test]
fn tbdb_golden_dump() {
    insta::assert_snapshot!(apb_tb().debug_dump());
}

#[test]
fn tbdb_round_trip_and_index() {
    let tb = apb_tb();
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(TESTBENCH_FILE);
    tb.write_to(&p).unwrap();
    assert_eq!(TbDb::open(&p).unwrap(), tb);

    // index.json lists the testbench; Design loads it.
    let idx = DesignIndex::new("slang", &[]).with_testbench();
    idx.write_to(dir.path().join("index.json")).unwrap();
    let d = Design::open(dir.path().join("index.json")).unwrap();
    assert_eq!(d.testbench().unwrap().unwrap(), tb);

    // Additive: an index without the entry loads and has no testbench.
    let plain =
        format!("{{\"schema_version\":{SCHEMA_VERSION},\"slang_version\":\"s\",\"roots\":[]}}");
    std::fs::write(dir.path().join("index.json"), plain).unwrap();
    let d = Design::open(dir.path().join("index.json")).unwrap();
    assert!(d.index().testbench.is_none());
    assert!(d.testbench().unwrap().is_none());
    let text = serde_json::to_string(&DesignIndex::new("s", &[])).unwrap();
    assert!(!text.contains("testbench"));
}

#[test]
fn tbdb_schema_mismatch_and_corruption() {
    let tb = apb_tb();
    let bytes = tb.to_bytes().unwrap();
    let mut old = bytes.clone();
    old[8..12].copy_from_slice(&4u32.to_le_bytes());
    assert!(matches!(
        TbDb::from_bytes(&old),
        Err(DbError::SchemaMismatch {
            found: 4,
            expected: 7
        })
    ));
    assert_eq!(SCHEMA_VERSION, 7);
    let mut bad = bytes.clone();
    let n = bad.len();
    bad[n - 1] ^= 0xff;
    assert!(matches!(TbDb::from_bytes(&bad), Err(DbError::Checksum)));
    assert!(matches!(
        TbDb::from_bytes(&bytes[..30]),
        Err(DbError::Truncated)
    ));
    // a module file is not a testbench file
    let m = ModuleDbBuilder::new("m").build().to_bytes().unwrap();
    assert!(matches!(TbDb::from_bytes(&m), Err(DbError::BadMagic)));
    assert!(TbDb::from_bytes(&[]).is_err());
    // version bump invalidates index.json too
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("index.json"),
        "{\"schema_version\":4,\"slang_version\":\"s\",\"roots\":[],\"testbench\":\"testbench.rtlvdb\"}",
    )
    .unwrap();
    assert!(Design::open(dir.path().join("index.json")).is_err());
}

// ------------------------------------------------------------------ rules

/// Minimal builder helpers for the rule tests.
struct B {
    b: TbDbBuilder,
}

impl B {
    fn new() -> Self {
        B {
            b: TbDbBuilder::new(),
        }
    }
    fn class(&mut self, name: &str, base: &str, kind: ComponentKind) -> TbClassId {
        self.b
            .add_class(name, "p", "", &[base, "uvm_component"], kind, Loc::NONE)
    }
    fn kid(&mut self, c: TbClassId, member: &str, class: &str) {
        self.b.add_child(
            c,
            child(
                member,
                NameSpec::Literal(member),
                class,
                CondSpec::None,
                Loc::NONE,
            ),
        );
    }
    fn set(&mut self, c: Option<TbClassId>, ctx: ConfigCtx, path: &str, field: &str, v: &str) {
        let spec = ConfigSetSpec {
            ctx,
            path: NameSpec::Literal(path),
            field,
            value: v,
            value_type: "",
            condition: CondSpec::None,
            loc: Loc::NONE,
        };
        match c {
            Some(c) => self.b.add_config_set(c, spec),
            None => self.b.add_module_config_set("tb", spec),
        };
    }
}

fn classes(t: &ComponentTree) -> Vec<(String, String)> {
    t.nodes
        .iter()
        .map(|n| (n.path.replace("uvm_test_top", "T"), n.class.clone()))
        .collect()
}

#[test]
fn type_and_inst_overrides() {
    let mut b = B::new();
    let t = b.class("t", "uvm_test", ComponentKind::Test);
    let e = b.class("e", "uvm_env", ComponentKind::Env);
    for c in ["a", "a2", "a3", "a4", "m"] {
        b.class(c, "uvm_component", ComponentKind::Component);
    }
    b.b.set_build_phase(t, true).set_build_phase(e, true);
    b.kid(t, "env", "e");
    for m in ["x", "y", "z1", "z2"] {
        b.kid(e, m, "a");
    }
    // later type override replaces earlier one
    b.b.add_type_override(t, "a", "a2", Loc::NONE);
    b.b.add_type_override(t, "a", "a3", Loc::NONE);
    // instance override (relative to t) beats type override; glob with '?'
    b.b.add_inst_override(t, "env.z?", true, "a", "a4", Loc::NONE);
    // absolute instance override on full path
    b.b.add_inst_override(t, "uvm_test_top.env.y", false, "a", "m", Loc::NONE);
    // chained: m -> a2 through type override
    b.b.add_type_override(t, "m", "a2", Loc::NONE);
    b.b.add_override_unknown(t, "set_type_override_by_name(s, d)", Loc::NONE);
    let tb = b.b.build();
    let tree = resolve_testbench(&tb, "t").unwrap();
    let got = classes(&tree);
    let want: Vec<(String, String)> = [
        ("T", "t"),
        ("T.env", "e"),
        ("T.env.x", "a3"),
        ("T.env.y", "a2"),
        ("T.env.z1", "a4"),
        ("T.env.z2", "a4"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    assert_eq!(got, want);
    let z = tree.node("uvm_test_top.env.z1").unwrap();
    assert_eq!(z.declared_class, "a");
    assert_eq!(
        z.override_info.as_ref().unwrap().inst_pattern.as_deref(),
        Some("uvm_test_top.env.z?")
    );
    assert_eq!(tree.issues.len(), 1);
    assert!(tree.issues[0].text.contains("set_type_override_by_name"));
}

#[test]
fn override_set_in_child_build_reaches_later_builds_only() {
    // UVM order: env's build sets an override after env itself was created by the test.
    let mut b = B::new();
    let t = b.class("t", "uvm_test", ComponentKind::Test);
    let e = b.class("e", "uvm_env", ComponentKind::Env);
    let a = b.class("a", "uvm_component", ComponentKind::Component);
    b.class("e2", "uvm_env", ComponentKind::Env);
    b.class("a2", "uvm_component", ComponentKind::Component);
    b.b.set_build_phase(t, true)
        .set_build_phase(e, true)
        .set_build_phase(a, true);
    b.kid(t, "env", "e");
    b.kid(e, "x", "a");
    b.kid(a, "leaf", "a");
    b.b.add_type_override(e, "e", "e2", Loc::NONE);
    b.b.add_type_override(e, "a", "a2", Loc::NONE);
    let tree = resolve_testbench(&b.b.build(), "t").unwrap();
    let got = classes(&tree);
    assert_eq!(got[1], ("T.env".into(), "e".into()));
    assert_eq!(got[2], ("T.env.x".into(), "a2".into()));
    assert_eq!(got.len(), 3, "a2 has no build: {got:?}");
}

/// Test > env > agent `ag` (+ `ag2`), agent has `drv` ActiveOnly and `mon2` PassiveOnly.
fn active_tb(f: impl FnOnce(&mut B, TbClassId, TbClassId, TbClassId)) -> ComponentTree {
    let mut b = B::new();
    let t = b.class("t", "uvm_test", ComponentKind::Test);
    let e = b.class("e", "uvm_env", ComponentKind::Env);
    let a = b.class("ag", "uvm_agent", ComponentKind::Agent);
    b.class("d", "uvm_driver", ComponentKind::Driver);
    b.class("m", "uvm_monitor", ComponentKind::Monitor);
    b.b.set_build_phase(t, true)
        .set_build_phase(e, true)
        .set_build_phase(a, true);
    b.kid(t, "env", "e");
    b.kid(e, "ag", "ag");
    b.kid(e, "ag2", "ag");
    b.b.add_child(
        a,
        child(
            "drv",
            NameSpec::Literal("drv"),
            "d",
            CondSpec::ActiveOnly,
            Loc::NONE,
        ),
    );
    b.b.add_child(
        a,
        child(
            "mon2",
            NameSpec::Literal("mon2"),
            "m",
            CondSpec::PassiveOnly,
            Loc::NONE,
        ),
    );
    f(&mut b, t, e, a);
    resolve_testbench(&b.b.build(), "t").unwrap()
}

fn kids(t: &ComponentTree, agent: &str) -> Vec<String> {
    let i = t.node_index(&format!("uvm_test_top.env.{agent}")).unwrap();
    t.children(i).map(|c| t.nodes[c].name.clone()).collect()
}

#[test]
fn is_active_default_and_precedence() {
    // default ACTIVE
    let t = active_tb(|_, _, _, _| {});
    assert_eq!(kids(&t, "ag"), vec!["drv"]);
    // setter closer to the top wins: test says ACTIVE, env says PASSIVE
    let t = active_tb(|b, t, e, _| {
        b.set(
            Some(t),
            ConfigCtx::This,
            "env.ag",
            "is_active",
            "UVM_ACTIVE",
        );
        b.set(Some(e), ConfigCtx::This, "ag", "is_active", "UVM_PASSIVE");
    });
    assert_eq!(kids(&t, "ag"), vec!["drv"]);
    // module level (top) beats test
    let t = active_tb(|b, t, _, _| {
        b.set(
            None,
            ConfigCtx::Absolute,
            "*.ag",
            "is_active",
            "UVM_PASSIVE",
        );
        b.set(
            Some(t),
            ConfigCtx::This,
            "env.ag",
            "is_active",
            "UVM_ACTIVE",
        );
    });
    assert_eq!(kids(&t, "ag"), vec!["mon2"]);
    assert_eq!(kids(&t, "ag2"), vec!["drv"]);
    // same level: the later one wins
    let t = active_tb(|b, _, e, _| {
        b.set(Some(e), ConfigCtx::This, "ag*", "is_active", "UVM_PASSIVE");
        b.set(Some(e), ConfigCtx::This, "ag2", "is_active", "UVM_ACTIVE");
    });
    assert_eq!(kids(&t, "ag"), vec!["mon2"]);
    assert_eq!(kids(&t, "ag2"), vec!["drv"]);
    // unresolved value -> both children Conditional
    let t = active_tb(|b, _, e, _| {
        b.set(Some(e), ConfigCtx::This, "ag", "is_active", "cfg.mode");
    });
    assert_eq!(kids(&t, "ag"), vec!["drv", "mon2"]);
    let d = t.node("uvm_test_top.env.ag.drv").unwrap();
    assert!(matches!(&d.status, NodeStatus::Conditional(s) if s.contains("cfg.mode")));
    // agent build without super: uvm_agent never reads is_active -> ACTIVE
    let t = active_tb(|b, _, e, a| {
        b.set(Some(e), ConfigCtx::This, "ag", "is_active", "UVM_PASSIVE");
        b.b.set_build_phase(a, false);
    });
    assert_eq!(kids(&t, "ag"), vec!["drv"]);
    // Other condition -> Conditional(text)
    let t = active_tb(|b, _, _, a| {
        b.b.add_child(
            a,
            child(
                "cov",
                NameSpec::Literal("cov"),
                "m",
                CondSpec::Other("cfg.has_cov"),
                Loc::NONE,
            ),
        );
    });
    let c = t.node("uvm_test_top.env.ag.cov").unwrap();
    assert_eq!(
        c.status,
        NodeStatus::Conditional("only if cfg.has_cov".into())
    );
}

#[test]
fn loop_expansion_known_and_unknown_count() {
    let mut b = B::new();
    let t = b.class("t", "uvm_test", ComponentKind::Test);
    let e = b.class("e", "uvm_env", ComponentKind::Env);
    b.class("a", "uvm_component", ComponentKind::Component);
    b.b.set_build_phase(t, true)
        .set_build_phase(e, true)
        .set_connect_phase(e, false);
    b.kid(t, "env", "e");
    let lp = |member: &'static str, name, count| ChildSpec {
        member,
        index: Some("i"),
        name,
        class: "a",
        condition: CondSpec::None,
        multiplicity: MultSpec::Loop { count, var: "i" },
        loc: Loc::NONE,
    };
    let c1 = lp(
        "ks",
        NameSpec::Format {
            template: "k%d",
            var: "i",
        },
        Some(3),
    );
    let c2 = lp(
        "slaves",
        NameSpec::Format {
            template: "slave_%0d",
            var: "i",
        },
        None,
    );
    let c3 = lp("q", NameSpec::Unknown("names[i]"), Some(1));
    b.b.add_child(e, c1).add_child(e, c2).add_child(e, c3);
    b.b.add_port(
        TbClassId(2),
        "ap",
        PortFamily::Analysis,
        PortRole::Port,
        "",
        false,
    );
    b.b.add_port(
        TbClassId(2),
        "imp",
        PortFamily::Analysis,
        PortRole::Imp,
        "",
        false,
    );
    b.b.add_connection(
        e,
        "ks[i].ap",
        "slaves[i].imp",
        CondSpec::None,
        MultSpec::Loop {
            count: Some(2),
            var: "i",
        },
        Loc::NONE,
    );
    b.b.add_connection(
        e,
        "ks[2].ap",
        "ks[0].imp",
        CondSpec::None,
        MultSpec::One,
        Loc::NONE,
    );
    let tree = resolve_testbench(&b.b.build(), "t").unwrap();
    let names: Vec<&str> = tree
        .children(1)
        .map(|i| tree.nodes[i].name.as_str())
        .collect();
    assert_eq!(names, vec!["k0", "k1", "k2", "q[0]", "slave_[*]"]);
    let s = tree.node("uvm_test_top.env.slave_[*]").unwrap();
    assert!(s.unknown_count);
    assert!(matches!(&s.status, NodeStatus::Conditional(t) if t == "loop over i, count unknown"));
    let q = tree.node("uvm_test_top.env.q[0]").unwrap();
    assert_eq!(q.status, NodeStatus::Unknown("names[i]".into()));
    let edges: Vec<(&str, &str)> = tree
        .edges
        .iter()
        .map(|e| (e.port.as_str(), e.provider.as_str()))
        .collect();
    assert_eq!(
        edges,
        vec![
            ("uvm_test_top.env.k0.ap", "uvm_test_top.env.slave_[*].imp"),
            ("uvm_test_top.env.k1.ap", "uvm_test_top.env.slave_[*].imp"),
            ("uvm_test_top.env.k2.ap", "uvm_test_top.env.k0.imp"),
        ]
    );
    assert!(matches!(tree.edges[0].status, NodeStatus::Conditional(_)));
    assert_eq!(tree.edges[2].status, NodeStatus::Certain);
}

#[test]
fn phase_inheritance_with_and_without_super() {
    let mut b = B::new();
    let base = b.class("base", "uvm_test", ComponentKind::Test);
    let with_super =
        b.b.add_class("ws", "p", "", &["base"], ComponentKind::Test, Loc::NONE);
    let no_super =
        b.b.add_class("ns", "p", "", &["base"], ComponentKind::Test, Loc::NONE);
    let inherits =
        b.b.add_class("inh", "p", "", &["base"], ComponentKind::Test, Loc::NONE);
    b.class("a", "uvm_component", ComponentKind::Component);
    b.b.set_build_phase(base, true)
        .set_connect_phase(base, true);
    b.kid(base, "x", "a");
    b.b.add_port(
        TbClassId(4),
        "p",
        PortFamily::Put,
        PortRole::Port,
        "",
        false,
    );
    b.b.add_port(TbClassId(4), "e", PortFamily::Put, PortRole::Imp, "", false);
    b.b.add_connection(base, "x.p", "y.e", CondSpec::None, MultSpec::One, Loc::NONE);
    b.b.set_build_phase(with_super, true)
        .set_connect_phase(with_super, true);
    b.kid(with_super, "y", "a");
    b.b.set_build_phase(no_super, false)
        .set_connect_phase(no_super, false);
    b.kid(no_super, "y", "a");
    let tb = b.b.build();
    let names = |test| {
        let t = resolve_testbench(&tb, test).unwrap();
        let n: Vec<String> = t.nodes.iter().skip(1).map(|n| n.name.clone()).collect();
        (n, t.edges.len())
    };
    assert_eq!(names("ws"), (vec!["x".into(), "y".into()], 1));
    assert_eq!(names("ns"), (vec!["y".into()], 0));
    // inherited method: base's children; connect refers to missing `y` -> Unknown edge
    let t = resolve_testbench(&tb, "inh").unwrap();
    assert_eq!(t.nodes.len(), 2);
    assert!(matches!(&t.edges[0].status, NodeStatus::Unknown(s) if s.contains("`y`")));
    let _ = inherits;
    let e = &resolve_testbench(&tb, "ws").unwrap().edges[0];
    assert_eq!((e.family, e.flow), (PortFamily::Put, Flow::Forward));
}

#[test]
fn lifted_connections_full_paths_and_builtin_ports() {
    let mut b = B::new();
    let t = b.class("t", "uvm_test", ComponentKind::Test);
    let e = b.class("e", "uvm_env", ComponentKind::Env);
    let a = b.class("ag", "uvm_agent", ComponentKind::Agent);
    let m = b.class("mon", "uvm_monitor", ComponentKind::Monitor);
    b.b.set_build_phase(t, true)
        .set_build_phase(e, true)
        .set_build_phase(a, true);
    b.b.set_connect_phase(e, true);
    b.kid(t, "env", "e");
    b.kid(e, "agt", "ag");
    b.kid(e, "fifo", "uvm_tlm_analysis_fifo#(item)");
    b.kid(a, "m", "mon");
    b.b.add_port(m, "ap", PortFamily::Analysis, PortRole::Port, "item", false);
    b.b.add_connection(
        e,
        "agt.m.ap",
        "fifo.analysis_export",
        CondSpec::None,
        MultSpec::One,
        Loc::NONE,
    );
    b.b.add_connection_unknown(e, "cfg.port.connect(x)", Loc::NONE);
    let tree = resolve_testbench(&b.b.build(), "t").unwrap();
    let ed = &tree.edges[0];
    assert_eq!(ed.port, "uvm_test_top.env.agt.m.ap");
    assert_eq!(ed.provider, "uvm_test_top.env.fifo.analysis_export");
    assert_eq!((ed.family, ed.flow), (PortFamily::Analysis, Flow::Forward));
    assert_eq!(
        tree.nodes[ed.port_node.unwrap()].path,
        "uvm_test_top.env.agt.m"
    );
    let fifo = tree.node("uvm_test_top.env.fifo").unwrap();
    assert_eq!(fifo.kind, ComponentKind::Fifo);
    assert_eq!(fifo.ports[0].name, "analysis_export");
    // UVM declares the fifo's analysis_export as a uvm_analysis_imp
    assert_eq!(fifo.ports[0].role, PortRole::Imp);
    assert!(fifo.ports[0].builtin);
    assert!(
        tree.issues
            .iter()
            .any(|i| i.text.contains("cfg.port.connect"))
    );
}

#[test]
fn vif_bindings_globs_and_relative_ctx() {
    let mut b = B::new();
    let t = b.class("t", "uvm_test", ComponentKind::Test);
    let e = b.class("e", "uvm_env", ComponentKind::Env);
    let d = b.class("d", "uvm_driver", ComponentKind::Driver);
    b.b.set_build_phase(t, true)
        .set_build_phase(e, true)
        .set_build_phase(d, true);
    b.kid(t, "env", "e");
    for m in ["d1", "d2", "dyy"] {
        b.kid(e, m, "d");
    }
    let get = |field| ConfigGetSpec {
        ctx: ConfigCtx::This,
        path: "",
        field,
        value_type: "virtual bus_if",
        var: "vif",
        loc: Loc::NONE,
    };
    b.b.add_config_get(d, get("vif"));
    b.b.add_config_get(d, get("other"));
    let s = |ctx, path, field, value, ty| ConfigSetSpec {
        ctx,
        path: NameSpec::Literal(path),
        field,
        value,
        value_type: ty,
        condition: CondSpec::None,
        loc: Loc::NONE,
    };
    b.b.add_module_config_set(
        "tb",
        s(
            ConfigCtx::Absolute,
            "uvm_test_top.env.d?",
            "vif",
            "tb.bus0",
            "virtual bus_if",
        ),
    );
    // wrong type: ignored
    b.b.add_module_config_set(
        "tb",
        s(
            ConfigCtx::Absolute,
            "*",
            "vif",
            "tb.other",
            "virtual other_if",
        ),
    );
    // class set relative to env; lower precedence than module set for d1/d2
    b.b.add_config_set(e, s(ConfigCtx::This, "d*", "vif", "tb.bus1", "bus_if"));
    let tree = resolve_testbench(&b.b.build(), "t").unwrap();
    let v: Vec<(String, &str, bool)> = tree
        .vif_bindings
        .iter()
        .map(|v| {
            (
                v.component.replace("uvm_test_top.env.", ""),
                v.rtl_path.as_str(),
                v.from_module,
            )
        })
        .collect();
    assert_eq!(
        v,
        vec![
            ("d1".into(), "tb.bus0", true),
            ("d2".into(), "tb.bus0", true),
            ("dyy".into(), "tb.bus1", false),
        ]
    );
    assert_eq!(
        tree.issues
            .iter()
            .filter(|i| i.text.contains("`other`"))
            .count(),
        3
    );
}

#[test]
fn glob_matching() {
    assert!(uvm_glob_match("uvm_test_top.env.*", "uvm_test_top.env.a.b"));
    assert!(!uvm_glob_match("uvm_test_top.env.*", "uvm_test_top.env"));
    assert!(uvm_glob_match("*", ""));
    assert!(uvm_glob_match("a?c", "abc"));
    assert!(!uvm_glob_match("a?c", "ac"));
    assert!(uvm_glob_match("a+", "ab"));
    assert!(!uvm_glob_match("a+", "a"));
}

#[test]
fn malformed_tbdb_input_never_panics() {
    // cyclic bases, self-instantiating class, huge loop count
    let mut b = TbDbBuilder::new();
    let t = b.add_class("t", "", "", &["t"], ComponentKind::Test, Loc::NONE);
    let x = b.add_class("x", "", "", &["y"], ComponentKind::Component, Loc::NONE);
    let y = b.add_class("y", "", "", &["x"], ComponentKind::Component, Loc::NONE);
    b.set_build_phase(t, true)
        .set_build_phase(x, true)
        .set_build_phase(y, true);
    b.add_child(
        t,
        child("a", NameSpec::Literal("a"), "x", CondSpec::None, Loc::NONE),
    );
    b.add_child(
        x,
        child("a", NameSpec::Literal("a"), "x", CondSpec::None, Loc::NONE),
    );
    b.add_child(
        x,
        child("a", NameSpec::Literal("a"), "x", CondSpec::None, Loc::NONE),
    );
    let small = b.build();
    let tree = resolve_testbench(&small, "t").unwrap();
    assert!(tree.issues.iter().any(|i| i.text.contains("duplicate")));
    assert!(tree.issues.iter().any(|i| i.text.contains("recursive")));
    let mut b = TbDbBuilder::new();
    let t = b.add_class("t", "", "", &["t"], ComponentKind::Test, Loc::NONE);
    b.set_build_phase(t, true);
    b.add_child(
        t,
        ChildSpec {
            member: "many",
            index: None,
            name: NameSpec::Format {
                template: "m%0d",
                var: "i",
            },
            class: "uvm_component",
            condition: CondSpec::None,
            multiplicity: MultSpec::Loop {
                count: Some(u32::MAX),
                var: "i",
            },
            loc: Loc::NONE,
        },
    );
    let tree = resolve_testbench(&b.build(), "t").unwrap();
    assert!(tree.nodes.len() <= 50_001);
    assert!(tree.issues.iter().any(|i| i.text.contains("too many")));
}

// ------------------------------------------------------------------ proptest

fn arb_tb(seed: u64, n: usize) -> TbDb {
    let mut r = seed | 1;
    let mut next = move |m: u64| {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r % m.max(1)
    };
    let kinds = [
        ComponentKind::Test,
        ComponentKind::Env,
        ComponentKind::Agent,
        ComponentKind::Driver,
        ComponentKind::Fifo,
    ];
    let mut b = TbDbBuilder::new();
    let names: Vec<String> = (0..n).map(|i| format!("c{i}")).collect();
    for i in 0..n {
        let base = if i > 0 && next(2) == 0 {
            names[next(i as u64) as usize].clone()
        } else {
            "uvm_component".to_owned()
        };
        let loc = b.loc("f.sv", next(500) as u32, next(80) as u32);
        let c = b.add_class(&names[i], "pkg", "", &[&base], kinds[next(5) as usize], loc);
        if next(2) == 0 {
            b.set_build_phase(c, next(2) == 0);
        }
        if next(2) == 0 {
            b.set_connect_phase(c, next(2) == 0);
        }
        for _ in 0..next(3) {
            // acyclic: children only of later classes, keeps trees small
            let cls = if i + 1 < n {
                names[i + 1 + next((n - i - 1) as u64) as usize].clone()
            } else {
                "uvm_monitor".to_owned()
            };
            let tmpl = format!("k_%0d_{}", next(9));
            let name = match next(3) {
                0 => NameSpec::Literal("m"),
                1 => NameSpec::Format {
                    template: &tmpl,
                    var: "i",
                },
                _ => NameSpec::Unknown("f()"),
            };
            let cond = match next(4) {
                0 => CondSpec::None,
                1 => CondSpec::ActiveOnly,
                2 => CondSpec::PassiveOnly,
                _ => CondSpec::Other("x"),
            };
            let mult = match next(3) {
                0 => MultSpec::One,
                1 => MultSpec::Loop {
                    count: Some(next(3) as u32),
                    var: "i",
                },
                _ => MultSpec::Loop {
                    count: None,
                    var: "i",
                },
            };
            b.add_child(
                c,
                ChildSpec {
                    member: "m",
                    index: if next(2) == 0 { Some("i") } else { None },
                    name,
                    class: &cls,
                    condition: cond,
                    multiplicity: mult,
                    loc,
                },
            );
        }
        if next(2) == 0 {
            b.add_port(c, "ap", PortFamily::Analysis, PortRole::Port, "t", false);
            b.add_connection(c, "m[i].ap", "m[0].ap", CondSpec::None, MultSpec::One, loc);
            b.add_connection_unknown(c, "z.connect(q)", loc);
        }
        match next(4) {
            0 => {
                b.add_type_override(c, &names[0], &names[n - 1], loc);
            }
            1 => {
                b.add_inst_override(c, "*", next(2) == 0, &names[0], "zz", loc);
            }
            2 => {
                b.add_override_unknown(c, "o", loc);
            }
            _ => {}
        }
        if next(2) == 0 {
            b.add_config_set(
                c,
                ConfigSetSpec {
                    ctx: ConfigCtx::This,
                    path: NameSpec::Literal("*"),
                    field: "is_active",
                    value: if next(2) == 0 { "UVM_PASSIVE" } else { "v" },
                    value_type: "",
                    condition: CondSpec::None,
                    loc,
                },
            );
            b.add_config_get(c, vif_get(loc));
        }
    }
    if next(2) == 0 {
        b.set_run_test("c0");
    }
    b.add_diagnostic("d", Loc::NONE);
    b.build()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn tbdb_round_trip_prop(seed in any::<u64>(), n in 1usize..7) {
        let tb = arb_tb(seed, n);
        let back = TbDb::from_bytes(&tb.to_bytes().unwrap()).unwrap();
        prop_assert_eq!(&back, &tb);
        prop_assert_eq!(back.debug_dump(), tb.debug_dump());
        // resolution is deterministic and total
        for t in tb.tests() {
            let a = resolve_testbench(&tb, t).unwrap();
            prop_assert_eq!(&a, &resolve_testbench(&back, t).unwrap());
        }
    }

    #[test]
    fn topology_parse_never_panics(s in ".{0,200}") {
        let _ = TopologyDump::parse(&s);
    }
}

// ------------------------------------------------------------------ overlay

fn presence(t: &ComponentTree, path: &str) -> Option<Presence> {
    t.node(path).unwrap().presence
}

fn base_tree() -> ComponentTree {
    resolve_testbench(&apb_tb(), "base_test").unwrap()
}

#[test]
fn overlay_confirmed() {
    let d = TopologyDump::read(data("confirmed.json")).unwrap();
    let t = overlay(&base_tree(), &d);
    assert_eq!(t.differences(), 0, "{}", t.dump());
    assert!(
        t.nodes
            .iter()
            .all(|n| n.presence == Some(Presence::Confirmed))
    );
    assert!(
        t.edges
            .iter()
            .all(|e| e.presence == Some(Presence::Confirmed))
    );
    assert!(t.issues.is_empty());
}

#[test]
fn overlay_static_only_passive_agent() {
    let d = TopologyDump::read(data("static_only_passive.json")).unwrap();
    let t = overlay(&base_tree(), &d);
    for p in ["drv", "sqr"] {
        let path = format!("uvm_test_top.env.slave_1.{p}");
        assert_eq!(presence(&t, &path), Some(Presence::StaticOnly));
    }
    let e = t
        .edges
        .iter()
        .find(|e| e.port.contains("slave_1.drv"))
        .unwrap();
    assert_eq!(e.presence, Some(Presence::StaticOnly));
    // 2 nodes + their 2 ports + 1 edge
    assert_eq!(t.differences(), 5, "{}", t.dump());
}

#[test]
fn overlay_runtime_only_extra_component() {
    let d = TopologyDump::read(data("runtime_only_extra.json")).unwrap();
    let t = overlay(&base_tree(), &d);
    let cov = t.node("uvm_test_top.env.cov").unwrap();
    assert_eq!(cov.presence, Some(Presence::RuntimeOnly));
    assert_eq!(cov.class, "apb_coverage");
    assert_eq!(t.nodes[cov.parent.unwrap()].path, "uvm_test_top.env");
    assert_eq!(cov.ports[0].presence, Some(Presence::RuntimeOnly));
    // uvm_* component below it is Internal, not a difference
    assert_eq!(
        presence(&t, "uvm_test_top.env.cov.fifo"),
        Some(Presence::Internal)
    );
    let e = t
        .edges
        .iter()
        .find(|e| e.provider == "uvm_test_top.env.cov.analysis_export")
        .unwrap();
    assert_eq!(e.presence, Some(Presence::RuntimeOnly));
    assert_eq!((e.family, e.flow), (PortFamily::Analysis, Flow::Forward));
    assert_eq!(t.differences(), 3, "{}", t.dump());
    // still pre-order with children sorted by name
    let env = t.node_index("uvm_test_top.env").unwrap();
    let names: Vec<&str> = t.children(env).map(|i| t.nodes[i].name.as_str()).collect();
    assert_eq!(
        names,
        ["cov", "master", "sb", "slave_0", "slave_1", "snoop"]
    );
}

#[test]
fn overlay_differing_class() {
    let d = TopologyDump::read(data("differing_class.json")).unwrap();
    let t = overlay(&base_tree(), &d);
    let n = t.node("uvm_test_top.env.master.drv").unwrap();
    assert_eq!(n.presence, Some(Presence::Confirmed));
    assert_eq!(n.runtime_class.as_deref(), Some("apb_err_driver"));
    assert_eq!(t.differences(), 1);
}

#[test]
fn overlay_t36_fixture_dumps() {
    let tb = apb_tb();
    for test in ["base_test", "override_test"] {
        let d = TopologyDump::read(fixture(&format!("topology_{test}.json"))).unwrap();
        let t = overlay(&resolve_testbench(&tb, test).unwrap(), &d);
        assert_eq!(t.differences(), 0, "{test}:\n{}", t.dump());
        for n in &t.nodes {
            let p = n.presence.unwrap();
            if n.path.contains("_fifo") {
                assert_eq!(p, Presence::Internal, "{}", n.path);
            } else {
                assert_eq!(p, Presence::Confirmed, "{}", n.path);
            }
        }
        let drv = t.node("uvm_test_top.env.master.drv").unwrap();
        assert!(
            drv.ports
                .iter()
                .any(|p| p.name == "rsp_port" && p.presence == Some(Presence::Internal))
        );
        assert!(
            t.edges
                .iter()
                .all(|e| matches!(e.presence, Some(Presence::Confirmed | Presence::Internal)))
        );
    }
    let d = TopologyDump::read(fixture("topology_mismatch.json")).unwrap();
    let t = overlay(&resolve_testbench(&tb, "base_test").unwrap(), &d);
    for p in ["drv", "sqr"] {
        let path = format!("uvm_test_top.env.slave_1.{p}");
        assert_eq!(presence(&t, &path), Some(Presence::StaticOnly));
    }
    assert_eq!(
        presence(&t, "uvm_test_top.env.cov"),
        Some(Presence::RuntimeOnly)
    );
    let sb = t.node("uvm_test_top.env.sb").unwrap();
    assert_eq!(sb.runtime_class.as_deref(), Some("apb_strict_scoreboard"));
    let diff_nodes: Vec<&str> = t
        .nodes
        .iter()
        .filter(|n| {
            matches!(
                n.presence,
                Some(Presence::StaticOnly | Presence::RuntimeOnly)
            ) || n.runtime_class.is_some()
        })
        .map(|n| n.path.as_str())
        .collect();
    assert_eq!(
        diff_nodes,
        [
            "uvm_test_top.env.cov",
            "uvm_test_top.env.sb",
            "uvm_test_top.env.slave_1.drv",
            "uvm_test_top.env.slave_1.sqr",
        ]
    );
}

#[test]
fn tree_from_dump_alone() {
    let d = TopologyDump::read(fixture("topology_base_test.json")).unwrap();
    let t = tree_from_dump(&d);
    assert_eq!(t.test, "base_test");
    assert_eq!(t.nodes[0].path, "uvm_test_top");
    assert_eq!(t.nodes[0].kind, ComponentKind::Test);
    let user: Vec<&str> = t
        .nodes
        .iter()
        .filter(|n| n.presence == Some(Presence::RuntimeOnly))
        .map(|n| n.path.as_str())
        .collect();
    assert_eq!(user.len(), 17, "{user:?}");
    assert!(
        t.nodes
            .iter()
            .all(|n| matches!(n.presence, Some(Presence::RuntimeOnly | Presence::Internal)))
    );
    let e = t
        .edges
        .iter()
        .find(|e| e.port == "uvm_test_top.env.master.drv.seq_item_port")
        .unwrap();
    assert_eq!((e.family, e.flow), (PortFamily::SeqItem, Flow::Reverse));
    assert_eq!(e.presence, Some(Presence::RuntimeOnly));
    assert_eq!(
        t.nodes[e.port_node.unwrap()].path,
        "uvm_test_top.env.master.drv"
    );
}

#[test]
fn overlay_test_name_mismatch_is_an_issue() {
    let d = TopologyDump::read(fixture("topology_override_test.json")).unwrap();
    let t = overlay(&base_tree(), &d);
    assert!(t.issues.iter().any(|i| i.text.contains("override_test")));
    assert_eq!(
        t.differences(),
        4,
        "root and drv classes differ:\n{}",
        t.dump()
    );
}

#[test]
fn malformed_dumps_error() {
    let cases = [
        ("malformed_not_json.json", "Json"),
        ("malformed_wrong_format.json", "Format"),
        ("malformed_wrong_version.json", "Version"),
        ("malformed_missing_components.json", "Invalid"),
        ("malformed_bad_role.json", "Invalid"),
        ("malformed_bad_path.json", "Invalid"),
        ("malformed_wrong_types.json", "Invalid"),
        ("malformed_top_array.json", "Invalid"),
    ];
    for (f, kind) in cases {
        let e = TopologyDump::read(data(f)).unwrap_err();
        assert!(format!("{e:?}").starts_with(kind), "{f}: {e:?}");
    }
    assert!(matches!(
        TopologyDump::read(data("does_not_exist.json")),
        Err(TopologyError::Io(_))
    ));
    assert!(matches!(
        TopologyDump::parse(""),
        Err(TopologyError::Json(_))
    ));
}
