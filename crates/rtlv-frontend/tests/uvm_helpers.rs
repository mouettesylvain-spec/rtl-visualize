//! T43: real-testbench gaps (ADR-0013, "Amended after the ibex/CVA6 trial"): helper
//! methods followed (virtual dispatch, flattened phases), `uvm_object` creates ignored,
//! kinds through `typedef`s, fifos created in `new` of a class without `build_phase`.
//! Fixture `tests/fixtures/uvm_helpers` plus inline testbenches; skip without
//! `RTLV_UVM_HOME` or slang.
use rtlv_db::*;
use rtlv_frontend::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn uvm_home() -> Option<PathBuf> {
    let home = std::env::var_os("RTLV_UVM_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|h| h.join("src/uvm_pkg.sv").is_file());
    if home.is_none() {
        eprintln!("SKIP: set RTLV_UVM_HOME to a UVM 1.2 tree (needs src/uvm_pkg.sv)");
        return None;
    }
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    home
}

fn build(files: Vec<PathBuf>, top: &str, home: PathBuf) -> TbDb {
    let dir = tempfile::tempdir().unwrap();
    let cfg = SlangConfig {
        files,
        top: Some(top.into()),
        uvm: Some(home),
        ..Default::default()
    };
    let out = build_design(&cfg, dir.path()).expect("build_design");
    TbDb::open(out.testbench.expect("a testbench")).unwrap()
}

fn fixture_tb(home: PathBuf) -> TbDb {
    let d = root().join("tests/fixtures/uvm_helpers");
    let files = ["hlp_if.sv", "hlp_dut.sv", "hlp_pkg.sv", "hlp_tb_top.sv"]
        .iter()
        .map(|f| d.join(f))
        .collect();
    build(files, "hlp_tb_top", home)
}

/// Source paths depend on the working directory: keep them from `tests/fixtures/`.
fn normalize(tb: &mut TbDb) {
    for s in &mut tb.strings {
        if let Some(i) = s.find("tests/fixtures/") {
            *s = s[i..].to_owned();
        } else if (s.ends_with(".svh") || s.ends_with(".sv"))
            && let Some(i) = s.rfind("/src/")
        {
            *s = format!("$UVM{}", &s[i..]);
        }
    }
}

fn class<'a>(tb: &'a TbDb, name: &str) -> &'a TbClass {
    tb.class(
        tb.class_by_name(name)
            .unwrap_or_else(|| panic!("no class {name}")),
    )
}

fn child_names(tb: &TbDb, c: &TbClass) -> Vec<String> {
    c.children
        .iter()
        .map(|ch| match ch.name {
            TbName::Literal(s) => tb.string(s).to_owned(),
            _ => "?".into(),
        })
        .collect()
}

#[test]
fn uvm_helpers_golden_tbdb_dump() {
    let Some(home) = uvm_home() else { return };
    let mut tb = fixture_tb(home);
    normalize(&mut tb);
    insta::assert_snapshot!("uvm_helpers_tbdb", tb.debug_dump());
}

#[test]
fn uvm_helpers_resolved_trees() {
    let Some(home) = uvm_home() else { return };
    let tb = fixture_tb(home);
    assert_eq!(tb.tests(), ["hlp_base_test", "hlp_big_test"]);
    assert_eq!(tb.default_test(), Some("hlp_base_test"));
    assert_eq!(tb.diagnostics.len(), 1, "{}", tb.debug_dump());
    for test in tb.tests() {
        let t = resolve_testbench(&tb, test).unwrap();
        // only the T47 macro diagnostic of the top module
        let macro_only = |i: &TreeIssue| i.text.contains("`HLP_VIF_SET");
        assert!(
            t.issues.len() == 1 && t.issues.iter().all(macro_only),
            "{test}: {:?}",
            t.issues
        );
        insta::assert_snapshot!(format!("uvm_helpers_tree_{test}"), t.dump());
    }
}

/// Rule by rule, on the fixture.
#[test]
fn uvm_helpers_rules() {
    let Some(home) = uvm_home() else { return };
    let tb = fixture_tb(home);
    // uvm_objects (created with `this`) are not classes of the TbDb nor children
    for o in ["hlp_agent_cfg", "hlp_env_cfg", "hlp_env_cntxt", "hlp_item"] {
        assert!(tb.class_by_name(o).is_none(), "{o}");
    }
    // extern build_phase -> helpers, flattened; UVM base reached -> `super` kept
    let env = class(&tb, "hlp_env");
    assert!(env.build.present && env.build.calls_super);
    assert_eq!(child_names(&tb, env), ["agent", "wide", "kv", "sb"]);
    assert!(env.connect.present && env.connect.calls_super);
    assert_eq!(env.connections.len(), 1);
    // overriding one helper: own flattened build, no super (the base records its own)
    let big = class(&tb, "hlp_big_env");
    assert!(big.build.present && !big.build.calls_super);
    assert_eq!(
        child_names(&tb, big),
        ["agent", "wide", "kv", "agent2", "agent3", "sb"]
    );
    assert!(
        !big.connect.present,
        "same dispatch: connect stays inherited"
    );
    let big_test = class(&tb, "hlp_big_test");
    assert!(big_test.build.present && !big_test.build.calls_super);
    assert_eq!(child_names(&tb, big_test), ["env"]);
    // typedef'd specializations: the effective class
    let wide = env.children.iter().find(|c| tb.string(c.member) == "wide");
    assert_eq!(tb.string(wide.unwrap().class), "hlp_param_agent#(16)");
    let agent = class(&tb, "hlp_param_agent#(16)");
    let sqr = agent
        .children
        .iter()
        .find(|c| tb.string(c.member) == "sequencer");
    assert_eq!(tb.string(sqr.unwrap().class), "uvm_sequencer#(hlp_item)");
    // fifo created in `new` of a class without build_phase
    let rsp = class(&tb, "hlp_rsp_sequencer");
    assert!(rsp.build.present && rsp.build.calls_super);
    assert_eq!(child_names(&tb, rsp), ["addr_ph_port_sequencer"]);
    let t = resolve_testbench(&tb, "hlp_big_test").unwrap();
    let k = |p: &str| t.node(p).map(|n| n.kind);
    assert_eq!(k("uvm_test_top.env"), Some(ComponentKind::Env));
    assert_eq!(t.node("uvm_test_top.env").unwrap().class, "hlp_big_env");
    assert_eq!(
        k("uvm_test_top.env.wide.sequencer"),
        Some(ComponentKind::Sequencer)
    );
    assert_eq!(k("uvm_test_top.env.wide"), Some(ComponentKind::Agent));
    assert_eq!(
        k("uvm_test_top.env.agent.sequencer.addr_ph_port_sequencer"),
        Some(ComponentKind::Fifo)
    );
    // flattened agent with `super` reaching uvm_agent: is_active still read
    assert!(t.node("uvm_test_top.env.agent2.monitor").is_some());
    assert!(t.node("uvm_test_top.env.agent2.driver").is_none());
    // T45: flattened `no-super` through a user base whose chain reaches uvm_agent
    let sub = class(&tb, "hlp_sub_agent");
    assert!(sub.build.present && !sub.build.calls_super && sub.build.reaches_uvm_base);
    assert!(!sub.connect.present);
    for c in ["monitor", "monitor2"] {
        assert!(
            t.node(&format!("uvm_test_top.env.agent3.{c}")).is_some(),
            "{c}"
        );
    }
    for c in ["driver", "sequencer"] {
        assert!(
            t.node(&format!("uvm_test_top.env.agent3.{c}")).is_none(),
            "{c}"
        );
    }
    // the other flattened `no-super` builds inline their user base down to UVM too
    assert!(big.build.reaches_uvm_base && big_test.build.reaches_uvm_base);
    for cfg in ["env_cfg", "env_cntxt"] {
        assert!(t.node(&format!("uvm_test_top.{cfg}")).is_none());
    }
    assert!(t.node("uvm_test_top.env.cntxt").is_none());
    assert!(t.node("uvm_test_top.env.agent.cfg").is_none());
    let e = t
        .edges
        .iter()
        .find(|e| e.port == "uvm_test_top.env.agent.monitor.addr_ph_port")
        .expect("addr_ph_port edge");
    assert_eq!(
        e.provider,
        "uvm_test_top.env.agent.sequencer.addr_ph_port_sequencer.analysis_export"
    );
    assert_eq!(e.status, NodeStatus::Certain);
}

/// T47: issue texts of macro-expanded code quote the invocation, located at it.
#[test]
fn uvm_helpers_macro_texts() {
    let Some(home) = uvm_home() else { return };
    let mut tb = fixture_tb(home);
    normalize(&mut tb);
    let [d] = tb.diagnostics.as_slice() else {
        panic!("{}", tb.debug_dump());
    };
    assert_eq!(
        tb.string(d.message),
        "uvm_config_db field is not a literal: `HLP_VIF_SET(bus_vif, 0)"
    );
    let at = (tb.string(d.loc.file), d.loc.line, d.loc.col);
    assert_eq!(at, ("tests/fixtures/uvm_helpers/hlp_tb_top.sv", 17, 5));
    let env = class(&tb, "hlp_macro_env");
    let [ch] = env.children.as_slice() else {
        panic!("{}", tb.debug_dump());
    };
    match ch.name {
        TbName::Unknown(t) => assert_eq!(tb.string(t), "`HLP_CREATE(extra, hlp_agent, 1)"),
        ref n => panic!("{n:?}"),
    }
    assert_eq!((ch.loc.line, ch.loc.col), (307, 7));
    assert!(!tb.debug_dump().contains("<Call>"));
}

/// T46: type parameters substituted through specializations (lowRISC `dv_base_agent`).
#[test]
fn uvm_helpers_type_parameters() {
    let Some(home) = uvm_home() else { return };
    let tb = fixture_tb(home);
    // specializations named with the actual types, defaults included (`MON_T`)
    let spec = "#(hlp_driver,hlp_rsp_sequencer,hlp_monitor,hlp_host_driver)";
    let base = class(&tb, &format!("hlp_base_agent{spec}"));
    let mid = class(&tb, &format!("hlp_mid_agent{spec}"));
    assert_eq!(tb.string(mid.bases[0]), format!("hlp_base_agent{spec}"));
    let kv = class(&tb, "hlp_kv_agent");
    assert_eq!(tb.string(kv.bases[0]), format!("hlp_mid_agent{spec}"));
    // creates through type parameters: the actual classes; the if/else `driver` is one
    // child under the enclosing condition, the created (derived) class per branch shown
    let ch = |n: &str| {
        let c = base.children.iter().find(|c| tb.string(c.member) == n);
        tb.string(c.unwrap_or_else(|| panic!("{n}")).class)
    };
    assert_eq!(ch("monitor"), "hlp_monitor");
    assert_eq!(ch("sequencer"), "hlp_rsp_sequencer");
    assert_eq!(ch("driver"), "hlp_host_driver");
    assert_eq!(child_names(&tb, base), ["monitor", "sequencer", "driver"]);
    let drv = base
        .children
        .iter()
        .find(|c| tb.string(c.member) == "driver");
    match drv.unwrap().condition {
        TbCond::Other(t) => assert!(
            tb.string(t)
                .ends_with("(host_mode ? hlp_host_driver : hlp_driver)"),
            "{}",
            tb.string(t)
        ),
        ref c => panic!("{c:?}"),
    }
    assert_eq!(tb.diagnostics.len(), 1, "{}", tb.debug_dump());
    let t = resolve_testbench(&tb, "hlp_base_test").unwrap();
    assert!(
        t.issues.iter().all(|i| i.text.contains("`HLP_VIF_SET")),
        "{:?}",
        t.issues
    );
    let k = |p: &str| t.node(p).map(|n| n.kind);
    assert_eq!(k("uvm_test_top.env.kv"), Some(ComponentKind::Agent));
    assert_eq!(k("uvm_test_top.env.kv.driver"), Some(ComponentKind::Driver));
    assert_eq!(
        k("uvm_test_top.env.kv.sequencer"),
        Some(ComponentKind::Sequencer)
    );
    assert_eq!(
        k("uvm_test_top.env.kv.monitor"),
        Some(ComponentKind::Monitor)
    );
    // the connection of the middle class reaches the fifo of the actual sequencer
    let e = t
        .edges
        .iter()
        .find(|e| e.port == "uvm_test_top.env.kv.monitor.addr_ph_port")
        .expect("kv addr_ph_port edge");
    assert_eq!(e.status, NodeStatus::Certain);
    assert!(
        t.edges
            .iter()
            .all(|e| !matches!(e.status, NodeStatus::Unknown(_)))
    );
}

/// T46: a type parameter that no specialization resolves (a generic class specialized
/// from a local variable of two specializations of another generic) stays as written,
/// with an issue, and nothing panics.
#[test]
fn unresolved_type_parameter_is_reported() {
    let Some(home) = uvm_home() else { return };
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("u46_pkg.sv");
    std::fs::write(
        &pkg,
        r#"package u46_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"
  class u46_drv extends uvm_driver#(uvm_sequence_item);
    `uvm_component_utils(u46_drv)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class u46_drv2 extends u46_drv;
    `uvm_component_utils(u46_drv2)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class u46_box #(type T = u46_drv) extends uvm_component;
    `uvm_component_param_utils(u46_box#(T))
    T d;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      d = T::type_id::create("d", this);
    endfunction
  endclass
  class u46_holder #(type D = u46_drv) extends uvm_component;
    `uvm_component_param_utils(u46_holder#(D))
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      u46_box#(D) b;
      super.build_phase(phase);
      b = u46_box#(D)::type_id::create("box", this);
    endfunction
  endclass
  class u46_env extends uvm_env;
    `uvm_component_utils(u46_env)
    u46_holder#(u46_drv) h1;
    u46_holder#(u46_drv2) h2;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      h1 = u46_holder#(u46_drv)::type_id::create("h1", this);
      h2 = u46_holder#(u46_drv2)::type_id::create("h2", this);
    endfunction
  endclass
endpackage
"#,
    )
    .unwrap();
    let top = dir.path().join("u46_top.sv");
    std::fs::write(
        &top,
        "module u46_top;
  import uvm_pkg::*;
  import u46_pkg::*;
endmodule
",
    )
    .unwrap();
    let tb = build(vec![pkg, top], "u46_top", home);
    let diags: Vec<&str> = tb
        .diagnostics
        .iter()
        .map(|d| tb.string(d.message))
        .collect();
    assert!(
        diags
            .iter()
            .any(|d| d.contains("type parameter `u46_pkg::u46_holder::D`")
                && d.contains("d = T::type_id::create")),
        "{diags:?}"
    );
    let boxes: Vec<&TbClass> = tb
        .classes
        .iter()
        .filter(|c| tb.string(c.name).starts_with("u46_box"))
        .collect();
    assert!(!boxes.is_empty());
    for b in boxes {
        assert_eq!(tb.string(b.children[0].class), "u46_pkg::u46_holder::D");
    }
    // resolving does not panic either (u46_env is not a test: an error is fine)
    let _ = resolve_testbench(&tb, "u46_env");
}

/// Recursion, depth limit, other components' methods, unassigned object creates, a
/// typedef'd port type, a derived class that changes nothing.
#[test]
fn helper_limits_and_diagnostics() {
    let Some(home) = uvm_home() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut deep = String::new();
    for i in 1..=9 {
        let body = if i == 9 {
            "z = u43_leaf::type_id::create(\"deep\", this);".to_owned()
        } else {
            format!("d{}();", i + 1)
        };
        deep += &format!("    function void d{i}(); {body} endfunction\n");
    }
    let pkg = dir.path().join("u43_pkg.sv");
    std::fs::write(
        &pkg,
        format!(
            r#"package u43_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"
  class u43_cfg extends uvm_object;
    `uvm_object_utils(u43_cfg)
    function new(string name = "u43_cfg"); super.new(name); endfunction
  endclass
  typedef uvm_analysis_port#(int) u43_ap_t;
  class u43_leaf extends uvm_component;
    `uvm_component_utils(u43_leaf)
    u43_ap_t ap;
    u43_leaf kid;
    function new(string name, uvm_component parent);
      super.new(name, parent);
      ap = new("ap", this);
    endfunction
    function void grow();
      kid = u43_leaf::type_id::create("kid", this);
    endfunction
  endclass
  class u43_env extends uvm_env;
    `uvm_component_utils(u43_env)
    u43_leaf a, b, z;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      super.build_phase(phase);
      void'(u43_cfg::type_id::create("cfg", this));
      loop_a();
      d1();
      a.grow();
    endfunction
    function void loop_a();
      a = u43_leaf::type_id::create("a", this);
      loop_b();
    endfunction
    function void loop_b();
      if (b == null) loop_a();
      b = u43_leaf::type_id::create("b", this);
    endfunction
{deep}  endclass
  class u43_env2 extends u43_env;
    `uvm_component_utils(u43_env2)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
endpackage
"#
        ),
    )
    .unwrap();
    let top = dir.path().join("u43_top.sv");
    std::fs::write(
        &top,
        "module u43_top;\n  import uvm_pkg::*;\n  import u43_pkg::*;\nendmodule\n",
    )
    .unwrap();
    let tb = build(vec![pkg, top], "u43_top", home);
    let env = class(&tb, "u43_env");
    assert!(env.build.present && env.build.calls_super);
    // `loop_b` calls `loop_a` again: stopped; `d9` is the ninth nested helper: stopped
    assert_eq!(child_names(&tb, env), ["a", "b"]);
    let diags: Vec<&str> = tb
        .diagnostics
        .iter()
        .map(|d| tb.string(d.message))
        .collect();
    assert_eq!(diags.len(), 3, "{diags:?}");
    assert!(
        diags
            .iter()
            .any(|d| d.starts_with("recursive call to `loop_a`")),
        "{diags:?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.contains("deeper than 8") && d.contains("d9()")),
        "{diags:?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.contains("`grow` of another component") && d.contains("a.grow()")),
        "{diags:?}"
    );
    // a derived class that overrides nothing inherits the phase
    let env2 = class(&tb, "u43_env2");
    assert!(!env2.build.present && env2.children.is_empty());
    // typedef'd TLM port type
    let leaf = class(&tb, "u43_leaf");
    let ap = leaf
        .ports
        .iter()
        .find(|p| tb.string(p.name) == "ap")
        .unwrap();
    assert_eq!((ap.family, ap.role), (PortFamily::Analysis, PortRole::Port));
    assert_eq!(tb.string(ap.item_type), "int");
    // `grow` is not followed: no `kid` under the leaf, and the leaf has no build
    assert!(leaf.children.is_empty() && !leaf.build.present);
}
