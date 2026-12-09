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
    assert!(tb.diagnostics.is_empty(), "{}", tb.debug_dump());
    for test in tb.tests() {
        let t = resolve_testbench(&tb, test).unwrap();
        assert!(t.issues.is_empty(), "{test}: {:?}", t.issues);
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
    assert_eq!(child_names(&tb, env), ["agent", "wide", "sb"]);
    assert!(env.connect.present && env.connect.calls_super);
    assert_eq!(env.connections.len(), 1);
    // overriding one helper: own flattened build, no super (the base records its own)
    let big = class(&tb, "hlp_big_env");
    assert!(big.build.present && !big.build.calls_super);
    assert_eq!(child_names(&tb, big), ["agent", "wide", "agent2", "sb"]);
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
