//! T45a: `reaches_uvm_base` per class and phase (schema v7, ADR-0013 amendment T45).

use rtlv_db::*;

fn lit<'a>(member: &'a str, class: &'a str, condition: CondSpec<'a>) -> ChildSpec<'a> {
    ChildSpec {
        member,
        index: None,
        name: NameSpec::Literal(member),
        class,
        condition,
        multiplicity: MultSpec::One,
        loc: Loc::NONE,
    }
}

/// Test -> env -> agent `ag` (class `my_agent`, flattened `build_phase` without `super`)
/// extending a user base `base_agent` that has its own `build_phase`. The env sets
/// `is_active = UVM_PASSIVE` on the agent. `flatten` configures the agent's build phase.
fn flattened_tb(flatten: impl Fn(&mut TbDbBuilder, TbClassId)) -> TbDb {
    let mut b = TbDbBuilder::new();
    let loc = b.loc("p.sv", 1, 1);
    let t = b.add_class("t", "p", "", &["uvm_test"], ComponentKind::Test, loc);
    let e = b.add_class("e", "p", "", &["uvm_env"], ComponentKind::Env, loc);
    let base = b.add_class(
        "base_agent",
        "p",
        "",
        &["uvm_agent"],
        ComponentKind::Agent,
        loc,
    );
    let ag = b.add_class(
        "my_agent",
        "p",
        "",
        &["base_agent", "uvm_agent"],
        ComponentKind::Agent,
        loc,
    );
    b.add_class(
        "mon",
        "p",
        "",
        &["uvm_monitor"],
        ComponentKind::Monitor,
        loc,
    );
    b.add_class("drv", "p", "", &["uvm_driver"], ComponentKind::Driver, loc);
    b.add_class(
        "sqr",
        "p",
        "",
        &["uvm_sequencer"],
        ComponentKind::Sequencer,
        loc,
    );
    b.set_build_phase(t, true).set_build_phase(e, true);
    b.add_child(t, lit("env", "e", CondSpec::None));
    b.add_child(e, lit("ag", "my_agent", CondSpec::None));
    b.add_config_set(
        e,
        ConfigSetSpec {
            ctx: ConfigCtx::This,
            path: NameSpec::Literal("ag"),
            field: "is_active",
            value: "UVM_PASSIVE",
            value_type: "uvm_active_passive_enum",
            condition: CondSpec::None,
            loc,
        },
    );
    // The user base calls super (reaches uvm_agent); the flattened derived phase
    // inlines it, so it records no super plus its own children.
    b.set_build_phase(base, true);
    b.add_child(base, lit("mon", "mon", CondSpec::None));
    flatten(&mut b, ag);
    b.add_child(ag, lit("mon", "mon", CondSpec::None))
        .add_child(ag, lit("drv", "drv", CondSpec::ActiveOnly))
        .add_child(ag, lit("sqr", "sqr", CondSpec::ActiveOnly))
        .add_child(ag, lit("pmon", "mon", CondSpec::PassiveOnly));
    b.build()
}

fn kids(t: &ComponentTree, rel: &str) -> Vec<String> {
    let i = t
        .node_index(&format!("{TEST_TOP}.{rel}"))
        .unwrap_or_else(|| panic!("no node {rel}\n{}", t.dump()));
    let mut v: Vec<String> = t.children(i).map(|c| t.nodes[c].name.clone()).collect();
    v.sort();
    v
}

#[test]
fn flattened_agent_reaching_uvm_base_honours_passive() {
    let tb = flattened_tb(|b, ag| {
        b.set_build_phase(ag, false)
            .set_build_reaches_uvm_base(ag, true);
    });
    let c = tb.class(tb.class_by_name("my_agent").unwrap());
    assert!(c.build.present && !c.build.calls_super && c.build.reaches_uvm_base);
    let t = resolve_testbench(&tb, "t").unwrap();
    assert_eq!(kids(&t, "env.ag"), vec!["mon", "pmon"]);
    assert!(tb.debug_dump().contains("build no-super+uvm"));
}

#[test]
fn flattened_agent_not_reaching_uvm_base_is_always_active() {
    // Default of set_build_phase(_, false): reaches_uvm_base = false (pre-v7 behaviour).
    let tb = flattened_tb(|b, ag| {
        b.set_build_phase(ag, false);
    });
    assert!(
        !tb.class(tb.class_by_name("my_agent").unwrap())
            .build
            .reaches_uvm_base
    );
    let t = resolve_testbench(&tb, "t").unwrap();
    assert_eq!(kids(&t, "env.ag"), vec!["drv", "mon", "sqr"]);
    // Explicit false is the same.
    let tb = flattened_tb(|b, ag| {
        b.set_build_phase(ag, false)
            .set_build_reaches_uvm_base(ag, false);
    });
    let t = resolve_testbench(&tb, "t").unwrap();
    assert_eq!(kids(&t, "env.ag"), vec!["drv", "mon", "sqr"]);
}

#[test]
fn non_flattened_super_chain_unchanged() {
    // calls_super = true defers to the base (which reaches uvm_agent): passive applies,
    // and the base's own children come first through the chain.
    let tb = flattened_tb(|b, ag| {
        b.set_build_phase(ag, true);
    });
    let c = tb.class(tb.class_by_name("my_agent").unwrap());
    assert!(c.build.calls_super && c.build.reaches_uvm_base);
    let t = resolve_testbench(&tb, "t").unwrap();
    assert_eq!(kids(&t, "env.ag"), vec!["mon", "pmon"]);
}

#[test]
fn reaches_uvm_base_round_trips_and_connect_setter() {
    let tb = flattened_tb(|b, ag| {
        b.set_build_phase(ag, false)
            .set_build_reaches_uvm_base(ag, true)
            .set_connect_phase(ag, false)
            .set_connect_reaches_uvm_base(ag, true);
    });
    assert_eq!(tb.schema_version, 8);
    let back = TbDb::from_bytes(&tb.to_bytes().unwrap()).unwrap();
    assert_eq!(back, tb);
    let c = back.class(back.class_by_name("my_agent").unwrap());
    assert!(c.build.reaches_uvm_base && c.connect.reaches_uvm_base);
    assert!(c.connect.present && !c.connect.calls_super);
}

#[test]
fn v6_schema_is_rejected() {
    let mut tb = flattened_tb(|b, ag| {
        b.set_build_phase(ag, false);
    });
    tb.schema_version = 6;
    match TbDb::from_bytes(&tb.to_bytes().unwrap()) {
        Err(DbError::SchemaMismatch { found, expected }) => {
            assert_eq!((found, expected), (6, 8));
        }
        other => panic!("expected mismatch, got {other:?}"),
    }
}
