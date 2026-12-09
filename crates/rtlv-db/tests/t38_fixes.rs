//! T38: overlay and resolution fixes from the T37 review (ADR-0013 "Amended after T37").

use rtlv_db::*;

fn child<'a>(
    member: &'a str,
    index: Option<&'a str>,
    name: NameSpec<'a>,
    class: &'a str,
    condition: CondSpec<'a>,
    multiplicity: MultSpec<'a>,
) -> ChildSpec<'a> {
    ChildSpec {
        member,
        index,
        name,
        class,
        condition,
        multiplicity,
        loc: Loc::NONE,
    }
}

fn lit<'a>(member: &'a str, class: &'a str) -> ChildSpec<'a> {
    child(
        member,
        None,
        NameSpec::Literal(member),
        class,
        CondSpec::None,
        MultSpec::One,
    )
}

const ANY_I: MultSpec<'static> = MultSpec::Loop {
    count: None,
    var: "i",
};

/// Small testbench in the styles of the T37 `uvm_adv` fixture: an agent, a `foreach` over a
/// dynamic agent array (`mon_%0d`), a two-variable loop name (Unknown), a subscriber fed
/// through `analysis_export`, an analysis fifo read through `blocking_get_export`, and an
/// Unknown multi-dimensional connect.
fn adv_like() -> TbDb {
    let mut b = TbDbBuilder::new();
    let loc = b.loc("p.sv", 1, 1);
    let cls = |b: &mut TbDbBuilder, name: &str, base: &str, kind| {
        b.add_class(name, "p", "", &[base, "uvm_component"], kind, loc)
    };
    let t = cls(&mut b, "t", "uvm_test", ComponentKind::Test);
    let e = cls(&mut b, "e", "uvm_env", ComponentKind::Env);
    let a = cls(&mut b, "a", "uvm_agent", ComponentKind::Agent);
    let m = cls(&mut b, "mon", "uvm_monitor", ComponentKind::Monitor);
    cls(&mut b, "drv", "uvm_driver#(item)", ComponentKind::Driver);
    cls(
        &mut b,
        "s",
        "uvm_subscriber#(item)",
        ComponentKind::Subscriber,
    );
    for c in [t, e, a] {
        b.set_build_phase(c, true);
    }
    b.set_connect_phase(e, true);
    b.add_child(t, lit("env", "e"));
    b.add_child(e, lit("agt", "a"))
        .add_child(
            e,
            child(
                "mons",
                Some("i"),
                NameSpec::Format {
                    template: "mon_%0d",
                    var: "i",
                },
                "a",
                CondSpec::None,
                ANY_I,
            ),
        )
        .add_child(
            e,
            child(
                "lanes",
                Some("i"),
                NameSpec::Unknown("$sformatf(\"lane_%0d_%0d\", i, j)"),
                "a",
                CondSpec::None,
                ANY_I,
            ),
        )
        .add_child(e, lit("cov", "s"))
        .add_child(e, lit("fifo", "uvm_tlm_analysis_fifo#(item)"));
    b.add_port(e, "err_get", PortFamily::Get, PortRole::Port, "item", false);
    b.add_connection(
        e,
        "agt.m.ap",
        "cov.analysis_export",
        CondSpec::None,
        MultSpec::One,
        loc,
    );
    b.add_connection(
        e,
        "mons[i].m.ap",
        "cov.analysis_export",
        CondSpec::None,
        ANY_I,
        loc,
    );
    b.add_connection(
        e,
        "err_get",
        "fifo.blocking_get_export",
        CondSpec::None,
        MultSpec::One,
        loc,
    );
    b.add_connection_unknown(e, "lanes[i][j].m.ap.connect(fifo.analysis_export)", loc);
    b.add_child(a, lit("m", "mon")).add_child(
        a,
        child(
            "d",
            None,
            NameSpec::Literal("d"),
            "drv",
            CondSpec::Other("cfg.is_active == UVM_ACTIVE"),
            MultSpec::One,
        ),
    );
    b.add_port(m, "ap", PortFamily::Analysis, PortRole::Port, "item", false);
    b.build()
}

/// The dump a run of `adv_like` writes: two passive `mon_N`, one active lane, UVM run-time
/// port names and library type names, plus one component the static view does not know.
const ADV_DUMP: &str = r#"{"format":"rtlv-uvm-topology","version":1,"test":"t","uvm_version":"UVM-1.2",
 "components":[
  {"path":"uvm_test_top","type":"t"},
  {"path":"uvm_test_top.env","type":"e"},
  {"path":"uvm_test_top.env.agt","type":"a"},
  {"path":"uvm_test_top.env.agt.d","type":"drv"},
  {"path":"uvm_test_top.env.agt.m","type":"mon"},
  {"path":"uvm_test_top.env.cov","type":"s"},
  {"path":"uvm_test_top.env.extra","type":"mon"},
  {"path":"uvm_test_top.env.fifo","type":"uvm_tlm_analysis_fifo #(T)"},
  {"path":"uvm_test_top.env.lane_0_0","type":"a"},
  {"path":"uvm_test_top.env.lane_0_0.d","type":"drv"},
  {"path":"uvm_test_top.env.lane_0_0.m","type":"mon"},
  {"path":"uvm_test_top.env.mon_0","type":"a"},
  {"path":"uvm_test_top.env.mon_0.m","type":"mon"},
  {"path":"uvm_test_top.env.mon_1","type":"a"},
  {"path":"uvm_test_top.env.mon_1.m","type":"mon"}
 ],
 "ports":[
  {"path":"uvm_test_top.env.err_get","type":"uvm_blocking_get_port","role":"port","connected_to":["uvm_test_top.env.fifo.get_peek_export"]},
  {"path":"uvm_test_top.env.agt.d.seq_item_port","type":"uvm_seq_item_pull_port","role":"port","connected_to":[]},
  {"path":"uvm_test_top.env.agt.m.ap","type":"uvm_analysis_port","role":"port","connected_to":["uvm_test_top.env.cov.analysis_imp"]},
  {"path":"uvm_test_top.env.cov.analysis_imp","type":"uvm_analysis_imp","role":"imp","connected_to":[]},
  {"path":"uvm_test_top.env.fifo.analysis_export","type":"uvm_analysis_imp","role":"imp","connected_to":[]},
  {"path":"uvm_test_top.env.fifo.get_peek_export","type":"uvm_get_peek_imp","role":"imp","connected_to":[]},
  {"path":"uvm_test_top.env.fifo.put_export","type":"uvm_put_imp","role":"imp","connected_to":[]},
  {"path":"uvm_test_top.env.lane_0_0.d.seq_item_port","type":"uvm_seq_item_pull_port","role":"port","connected_to":[]},
  {"path":"uvm_test_top.env.lane_0_0.m.ap","type":"uvm_analysis_port","role":"port","connected_to":["uvm_test_top.env.fifo.analysis_export"]},
  {"path":"uvm_test_top.env.mon_0.m.ap","type":"uvm_analysis_port","role":"port","connected_to":["uvm_test_top.env.cov.analysis_imp"]},
  {"path":"uvm_test_top.env.mon_1.m.ap","type":"uvm_analysis_port","role":"port","connected_to":["uvm_test_top.env.cov.analysis_imp"]}
 ]}"#;

fn adv_overlay() -> ComponentTree {
    let tree = resolve_testbench(&adv_like(), "t").unwrap();
    overlay(&tree, &TopologyDump::parse(ADV_DUMP).unwrap())
}

fn p(rel: &str) -> String {
    format!("uvm_test_top.env.{rel}")
}

fn node<'a>(t: &'a ComponentTree, rel: &str) -> &'a TreeNode {
    t.node(&p(rel))
        .unwrap_or_else(|| panic!("no {rel}\n{}", t.dump()))
}

fn edge<'a>(t: &'a ComponentTree, a: &str, b: &str) -> Option<&'a TreeEdge> {
    t.edges
        .iter()
        .find(|e| e.port == p(a) && e.provider == p(b))
}

#[test]
fn unknown_count_loop_named_with_template_text() {
    let t = resolve_testbench(&adv_like(), "t").unwrap();
    let n = node(&t, "mon_[*]");
    assert!(n.unknown_count);
    // Unknown name: the member
    assert!(node(&t, "lanes[*]").unknown_count);
    assert!(edge(&t, "mon_[*].m.ap", "cov.analysis_export").is_some());
}

#[test]
fn condition_texts_are_short_phrases() {
    let t = resolve_testbench(&adv_like(), "t").unwrap();
    assert_eq!(
        node(&t, "agt.d").status,
        NodeStatus::Conditional("only if cfg.is_active == UVM_ACTIVE".into())
    );
    let loop_text = NodeStatus::Conditional("loop over i, count unknown".into());
    assert_eq!(node(&t, "mon_[*]").status, loop_text);
    // the edge of the loop: the same text once, not "...; loop count unknown"
    assert_eq!(
        edge(&t, "mon_[*].m.ap", "cov.analysis_export")
            .unwrap()
            .status,
        loop_text
    );
}

#[test]
fn builtin_subscriber_and_fifo_exports_are_imps() {
    let t = resolve_testbench(&adv_like(), "t").unwrap();
    let role = |c: &str, port: &str| {
        node(&t, c)
            .ports
            .iter()
            .find(|q| q.name == port)
            .map(|q| (q.role, q.builtin))
    };
    assert_eq!(role("cov", "analysis_export"), Some((PortRole::Imp, true)));
    assert_eq!(
        role("fifo", "blocking_get_export"),
        Some((PortRole::Imp, true))
    );
    // a user port keeps its declared role
    let env = t.node("uvm_test_top.env").unwrap();
    assert_eq!(env.ports[0].role, PortRole::Port);
}

#[test]
fn runtime_port_name_alias_table() {
    use ComponentKind::*;
    assert_eq!(
        runtime_port_name(Subscriber, "analysis_export"),
        "analysis_imp"
    );
    for p in [
        "blocking_get_export",
        "nonblocking_get_export",
        "get_export",
        "peek_export",
        "blocking_peek_export",
        "nonblocking_peek_export",
        "blocking_get_peek_export",
        "nonblocking_get_peek_export",
        "get_peek_export",
    ] {
        assert_eq!(runtime_port_name(Fifo, p), "get_peek_export", "{p}");
    }
    for p in [
        "blocking_put_export",
        "nonblocking_put_export",
        "put_export",
    ] {
        assert_eq!(runtime_port_name(Fifo, p), "put_export", "{p}");
    }
    assert_eq!(
        runtime_port_name(Fifo, "analysis_export"),
        "analysis_export"
    );
    // only for the UVM classes that create them so
    assert_eq!(
        runtime_port_name(Component, "analysis_export"),
        "analysis_export"
    );
    assert_eq!(runtime_port_name(Scoreboard, "get_export"), "get_export");
}

#[test]
fn overlay_of_a_correct_run_has_no_differences() {
    let t = adv_overlay();
    // only the component the static view does not know
    assert_eq!(t.differences(), 1, "{}", t.dump());
    assert_eq!(node(&t, "extra").presence, Some(Presence::RuntimeOnly));
}

#[test]
fn overlay_maps_uvm_alias_port_names() {
    let t = adv_overlay();
    for (a, b) in [
        ("agt.m.ap", "cov.analysis_export"),
        ("err_get", "fifo.blocking_get_export"),
    ] {
        assert_eq!(
            edge(&t, a, b).and_then(|e| e.presence),
            Some(Presence::Confirmed),
            "{a}\n{}",
            t.dump()
        );
    }
    let names = |c: &str| -> Vec<(String, Option<Presence>)> {
        node(&t, c)
            .ports
            .iter()
            .map(|q| (q.name.clone(), q.presence))
            .collect()
    };
    // one pin each, no run-time-only twin
    assert_eq!(
        names("cov"),
        [("analysis_export".to_owned(), Some(Presence::Confirmed))]
    );
    let fifo = names("fifo");
    assert!(fifo.contains(&("blocking_get_export".into(), Some(Presence::Confirmed))));
    assert!(!fifo.iter().any(|(n, _)| n == "get_peek_export"));
    assert!(
        !t.edges.iter().any(
            |e| e.provider.ends_with("analysis_imp") || e.provider.ends_with("get_peek_export")
        )
    );
}

#[test]
fn uvm_library_type_names_are_not_differences() {
    let t = adv_overlay();
    assert_eq!(node(&t, "fifo").runtime_class, None);
    // a user class with another specialization still differs
    let mut b = TbDbBuilder::new();
    b.add_class(
        "t",
        "p",
        "",
        &["uvm_test", "uvm_component"],
        ComponentKind::Test,
        Loc::NONE,
    );
    let tc = TbClassId(0);
    b.set_build_phase(tc, true);
    b.add_child(tc, lit("x", "my_comp#(8)"));
    b.add_child(tc, lit("f", "uvm_tlm_fifo#(item)"));
    let tree = resolve_testbench(&b.build(), "t").unwrap();
    let d = TopologyDump::parse(
        r#"{"format":"rtlv-uvm-topology","version":1,"test":"t","uvm_version":"UVM-1.2",
        "components":[{"path":"uvm_test_top","type":"t"},
        {"path":"uvm_test_top.x","type":"my_comp #(T)"},
        {"path":"uvm_test_top.f","type":"uvm_tlm_fifo #(T)"}],"ports":[]}"#,
    )
    .unwrap();
    let o = overlay(&tree, &d);
    assert_eq!(
        o.node("uvm_test_top.x").unwrap().runtime_class.as_deref(),
        Some("my_comp #(T)")
    );
    assert_eq!(o.node("uvm_test_top.f").unwrap().runtime_class, None);
}

#[test]
fn overlay_matches_template_loop_instances() {
    let t = adv_overlay();
    assert!(t.node(&p("mon_[*]")).is_none(), "{}", t.dump());
    for i in ["mon_0", "mon_1"] {
        let n = node(&t, i);
        assert_eq!(n.presence, Some(Presence::Confirmed), "{i}");
        assert!(!n.unknown_count);
        // the loop part of the status is settled by the run
        assert_eq!(n.status, NodeStatus::Certain);
        assert_eq!(n.kind, ComponentKind::Agent);
        assert_eq!(n.class, "a");
        assert_eq!(
            node(&t, &format!("{i}.m")).presence,
            Some(Presence::Confirmed)
        );
        // passive in the run: the conditional driver is static-only, not a difference
        let d = node(&t, &format!("{i}.d"));
        assert_eq!(d.presence, Some(Presence::StaticOnly));
        let e = edge(&t, &format!("{i}.m.ap"), "cov.analysis_export").unwrap();
        assert_eq!(e.presence, Some(Presence::Confirmed));
        assert_eq!(e.status, NodeStatus::Certain);
        assert_eq!(t.nodes[e.port_node.unwrap()].path, p(&format!("{i}.m")));
    }
    // parents and pre-order stay consistent after the expansion
    for (i, n) in t.nodes.iter().enumerate() {
        if let Some(par) = n.parent {
            assert!(par < i);
            assert!(n.path.starts_with(&format!("{}.", t.nodes[par].path)));
        }
    }
}

#[test]
fn overlay_matches_unknown_name_loop_by_class() {
    let t = adv_overlay();
    assert!(t.node(&p("lanes[*]")).is_none(), "{}", t.dump());
    let l = node(&t, "lane_0_0");
    assert_eq!(l.presence, Some(Presence::Confirmed));
    assert_eq!(l.status, NodeStatus::Certain);
    assert_eq!(node(&t, "lane_0_0.d").presence, Some(Presence::Confirmed));
    // the Unknown multi-dimensional connect stands for the run-time connection
    let e = edge(&t, "lane_0_0.m.ap", "fifo.analysis_export").unwrap();
    assert_eq!(e.presence, Some(Presence::Confirmed));
    assert!(matches!(&e.status, NodeStatus::Unknown(s) if s.contains("lanes[i][j]")));
    // `extra` has another class: not taken by the loop
    assert_eq!(node(&t, "extra").presence, Some(Presence::RuntimeOnly));
}

#[test]
fn unmatched_loop_stays_static_only() {
    let tree = resolve_testbench(&adv_like(), "t").unwrap();
    let d = TopologyDump::parse(
        r#"{"format":"rtlv-uvm-topology","version":1,"test":"t","uvm_version":"UVM-1.2",
        "components":[{"path":"uvm_test_top","type":"t"},{"path":"uvm_test_top.env","type":"e"},
        {"path":"uvm_test_top.env.mon_0","type":"other"}],"ports":[]}"#,
    )
    .unwrap();
    let t = overlay(&tree, &d);
    assert_eq!(node(&t, "mon_[*]").presence, Some(Presence::StaticOnly));
    assert_eq!(node(&t, "mon_0").presence, Some(Presence::RuntimeOnly));
}

#[test]
fn runtime_only_nodes_take_the_kind_of_a_known_class() {
    let t = adv_overlay();
    let x = node(&t, "extra");
    assert_eq!(x.kind, ComponentKind::Monitor);
    assert_eq!(x.base_chain, ["uvm_monitor", "uvm_component"]);
    // unknown classes: from the UVM base name, else COMP
    let alone = tree_from_dump(&TopologyDump::parse(ADV_DUMP).unwrap());
    assert_eq!(
        alone.node(&p("extra")).unwrap().kind,
        ComponentKind::Component
    );
    assert_eq!(alone.node(&p("fifo")).unwrap().kind, ComponentKind::Fifo);
}

#[test]
fn conditional_static_only_items_are_not_differences() {
    let tree = resolve_testbench(&adv_like(), "t").unwrap();
    // agt.d (Conditional) missing from the run, agt.m (Certain) missing too
    let d = TopologyDump::parse(
        r#"{"format":"rtlv-uvm-topology","version":1,"test":"t","uvm_version":"UVM-1.2",
        "components":[{"path":"uvm_test_top","type":"t"},{"path":"uvm_test_top.env","type":"e"},
        {"path":"uvm_test_top.env.agt","type":"a"}],"ports":[]}"#,
    )
    .unwrap();
    let t = overlay(&tree, &d);
    assert_eq!(node(&t, "agt.d").presence, Some(Presence::StaticOnly));
    assert_eq!(node(&t, "agt.m").presence, Some(Presence::StaticOnly));
    let certain_missing = t
        .nodes
        .iter()
        .filter(|n| n.presence == Some(Presence::StaticOnly) && n.status == NodeStatus::Certain)
        .count();
    assert!(certain_missing > 0);
    // agt.d and its seq_item_port are not counted; agt.m and its ap are
    let with_d = t.differences();
    let mut no_d = t.clone();
    no_d.nodes.retain(|n| n.path != p("agt.d"));
    assert_eq!(with_d, no_d.differences());
}

#[test]
fn abstract_classes_round_trip_and_are_not_tests() {
    let mut b = TbDbBuilder::new();
    let base = b.add_class(
        "a_base_test",
        "p",
        "",
        &["uvm_test", "uvm_component"],
        ComponentKind::Test,
        Loc::NONE,
    );
    b.set_abstract(base, true);
    for n in ["z_test", "m_test"] {
        b.add_class(
            n,
            "p",
            "",
            &["a_base_test", "uvm_test", "uvm_component"],
            ComponentKind::Test,
            Loc::NONE,
        );
    }
    b.set_run_test("a_base_test");
    let tb = b.build();
    assert!(tb.class(base).is_abstract);
    assert_eq!(tb.tests(), ["m_test", "z_test"]);
    // a run_test literal naming an abstract class is not a test: first concrete one
    assert_eq!(tb.default_test(), Some("m_test"));
    let back = TbDb::from_bytes(&tb.to_bytes().unwrap()).unwrap();
    assert_eq!(back, tb);
    assert!(back.class(base).is_abstract);
    let dump = tb.debug_dump();
    assert!(
        dump.contains("class p::a_base_test Test abstract bases"),
        "{dump}"
    );
    assert!(dump.contains("class p::m_test Test bases"), "{dump}");
    assert!(dump.starts_with("testbench (schema v8)"));
    // still resolvable when asked by name (the base of concrete tests)
    assert!(resolve_testbench(&tb, "a_base_test").is_ok());
}

#[test]
fn tbdb_diagnostics_reach_tree_issues() {
    let mut b = TbDbBuilder::new();
    let loc = b.loc("t.sv", 3, 5);
    b.add_class(
        "t",
        "p",
        "",
        &["uvm_test", "uvm_component"],
        ComponentKind::Test,
        loc,
    );
    b.add_diagnostic(
        "component created with a parent other than `this`; not shown",
        loc,
    );
    let t = resolve_testbench(&b.build(), "t").unwrap();
    let i = t
        .issues
        .iter()
        .find(|i| i.text.contains("parent other than"))
        .expect("diagnostic issue");
    assert_eq!(i.component, "");
    assert_eq!(
        i.loc,
        Some(SrcLoc {
            file: "t.sv".into(),
            line: 3,
            col: 5
        })
    );
    // kept through an overlay
    let d = TopologyDump::parse(
        r#"{"format":"rtlv-uvm-topology","version":1,"test":"t","uvm_version":"UVM-1.2",
        "components":[{"path":"uvm_test_top","type":"t"}],"ports":[]}"#,
    )
    .unwrap();
    assert!(
        overlay(&t, &d)
            .issues
            .iter()
            .any(|i| i.text.contains("parent other than"))
    );
}
