//! T33: UVM testbench extraction (ADR-0013). Tests that need UVM skip with a message
//! unless `RTLV_UVM_HOME` names a UVM 1.2 tree (with `src/uvm_pkg.sv`); all slang-backed
//! tests skip without slang.
use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures/uvm_apb").join(name)
}

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

/// The UVM installation, if the UVM tests can run.
fn uvm_home() -> Option<PathBuf> {
    let home = std::env::var_os("RTLV_UVM_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|h| h.join("src/uvm_pkg.sv").is_file());
    if home.is_none() {
        eprintln!("SKIP: set RTLV_UVM_HOME to a UVM 1.2 tree (needs src/uvm_pkg.sv)");
        return None;
    }
    have_slang().then_some(home).flatten()
}

fn apb_config(home: &Path) -> SlangConfig {
    SlangConfig {
        files: ["apb_if.sv", "apb_slave.sv", "apb_pkg.sv", "tb_top.sv"]
            .iter()
            .map(|f| fixture(f))
            .collect(),
        top: Some("tb_top".into()),
        uvm: Some(home.to_path_buf()),
        ..Default::default()
    }
}

fn unknown_config(home: &Path) -> SlangConfig {
    SlangConfig {
        files: vec![fixture("unknown/unk_pkg.sv"), fixture("unknown/unk_top.sv")],
        top: Some("unk_top".into()),
        uvm: Some(home.to_path_buf()),
        ..Default::default()
    }
}

/// Build into a fresh directory; the testbench as written and read back.
fn build(cfg: &SlangConfig) -> (tempfile::TempDir, DesignBuild, Option<TbDb>) {
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(cfg, dir.path()).expect("build_design");
    let design = Design::open(&out.index_path).expect("open");
    let tb = design.testbench().expect("testbench");
    assert_eq!(tb.is_some(), out.testbench.is_some());
    (dir, out, tb)
}

/// Source paths as slang names them depend on the working directory: keep the part
/// from `tests/fixtures/` (UVM files: from `src/`).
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

#[test]
fn uvm_apb_golden_tbdb_dump() {
    let Some(home) = uvm_home() else { return };
    let (_d, _out, tb) = build(&apb_config(&home));
    let mut tb = tb.expect("uvm_apb has a testbench");
    normalize(&mut tb);
    insta::assert_snapshot!("uvm_apb_tbdb", tb.debug_dump());
}

/// The README trees of `tests/fixtures/uvm_apb` (children sorted by name).
fn readme_tree(drv: &str, declared_note: &str) -> String {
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
    let mut s = String::from("  env apb_env ENV\n");
    s += &agent("master", true);
    s += "    sb apb_scoreboard SB ports[item_imp:Analysis/Imp]\n";
    s += &agent("slave_0", true);
    s += &agent("slave_1", true);
    s += &agent("snoop", false);
    s
}

const README_EDGES: &str = "\
edge uvm_test_top.env.master.mon.ap -> uvm_test_top.env.sb.item_imp Analysis Forward
edge uvm_test_top.env.snoop.mon.ap -> uvm_test_top.env.sb.item_imp Analysis Forward
edge uvm_test_top.env.master.drv.seq_item_port -> uvm_test_top.env.master.sqr.seq_item_export SeqItem Reverse
edge uvm_test_top.env.slave_0.drv.seq_item_port -> uvm_test_top.env.slave_0.sqr.seq_item_export SeqItem Reverse
edge uvm_test_top.env.slave_1.drv.seq_item_port -> uvm_test_top.env.slave_1.sqr.seq_item_export SeqItem Reverse
";

fn readme_vifs() -> String {
    let mut s = String::new();
    for a in ["master", "slave_0", "slave_1"] {
        for c in ["drv", "mon"] {
            s += &format!("vif uvm_test_top.env.{a}.{c}.vif = tb_top.bus (module)\n");
        }
    }
    s + "vif uvm_test_top.env.snoop.mon.vif = tb_top.bus (module)\n"
}

#[test]
fn uvm_apb_resolved_trees_match_readme() {
    let Some(home) = uvm_home() else { return };
    let (_d, _out, tb) = build(&apb_config(&home));
    let tb = tb.unwrap();
    assert_eq!(tb.tests(), ["base_test", "override_test"]);
    assert_eq!(tb.default_test(), Some("base_test"));
    assert!(tb.diagnostics.is_empty(), "{}", tb.debug_dump());
    for (test, drv, note) in [
        ("base_test", "apb_driver", ""),
        ("override_test", "apb_err_driver", " (declared apb_driver)"),
    ] {
        let t = resolve_testbench(&tb, test).unwrap();
        let want = format!(
            "test {test}\nuvm_test_top {test} TEST\n{}{README_EDGES}{}",
            readme_tree(drv, note),
            readme_vifs()
        );
        assert_eq!(t.dump(), want, "{test}");
        assert!(t.issues.is_empty(), "{test}: {:?}", t.issues);
        assert!(t.nodes.iter().all(|n| n.status == NodeStatus::Certain));
    }
}

#[test]
fn unknown_cases_are_recorded_with_text() {
    let Some(home) = uvm_home() else { return };
    let (_d, _out, tb) = build(&unknown_config(&home));
    let mut tb = tb.unwrap();
    normalize(&mut tb);
    let dump = tb.debug_dump();
    insta::assert_snapshot!("unknown_tbdb", dump);
    assert_eq!(tb.default_test(), Some("unk_test"));
    let env = tb.class(tb.class_by_name("unk_env").unwrap());
    let names: Vec<String> = env
        .children
        .iter()
        .map(|c| match c.name {
            TbName::Unknown(t) => format!("?{}", tb.string(t)),
            TbName::Literal(t) => tb.string(t).to_owned(),
            TbName::Format { template, .. } => format!("fmt {}", tb.string(template)),
        })
        .collect();
    // computed names keep their text; the foreach loop gives a format with count 3
    assert_eq!(
        names,
        [r#"?{prefix, "_a"}"#, "?pick()", "fmt c_%0d", "fifo"]
    );
    assert!(matches!(
        env.children[2].multiplicity,
        TbMult::Loop { count: Some(3), .. }
    ));
    // the fifo created with `new` keeps its UVM class
    assert_eq!(
        tb.string(env.children[3].class),
        "uvm_tlm_analysis_fifo#(unk_item)"
    );
    // non-literal override
    assert!(matches!(
        env.overrides.as_slice(),
        [TbOverride::Unknown { text, .. }] if tb.string(*text) == r#"set_type_override(other, "unk_comp")"#
    ));
    // connect on a function result; the plain one is understood
    match env.connections.as_slice() {
        [
            TbConnection::Unknown { text, loc },
            TbConnection::Path { .. },
        ] => {
            assert_eq!(tb.string(*text), "a.get_ap().connect(fifo.analysis_export)");
            assert!(loc.line > 0);
        }
        other => panic!("{other:?}"),
    }
    // `depth` is not a kept config_db field
    assert!(env.config_sets.is_empty());
    // the specialized classes are separate entries
    assert!(tb.class_by_name("unk_comp#(8)").is_some());
    assert!(tb.class_by_name("unk_comp#(4)").is_some());
    // resolution never fails on Unknown items
    let t = resolve_testbench(&tb, "unk_test").unwrap();
    assert!(
        t.nodes
            .iter()
            .any(|n| matches!(n.status, NodeStatus::Unknown(_)))
    );
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

/// The DUT databases do not depend on the UVM sources next to them.
#[test]
fn rtl_databases_identical_with_and_without_uvm() {
    let Some(home) = uvm_home() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let wrap = tmp.path().join("base_wrap.sv");
    std::fs::write(
        &wrap,
        "module base_wrap; logic c = 0, r = 0;\n  apb_if bus (.pclk(c), .presetn(r));\n  apb_slave dut (.bus(bus));\nendmodule\n",
    )
    .unwrap();
    let dut = |uvm: Option<PathBuf>| SlangConfig {
        files: vec![fixture("apb_if.sv"), fixture("apb_slave.sv"), wrap.clone()],
        top: Some("base_wrap".into()),
        uvm,
        ..Default::default()
    };
    let (a, out_a, tb_a) = build(&dut(None));
    // UVM offered but not needed by these sources: not added, nothing changes
    let (b, _, tb_b) = build(&dut(Some(home.clone())));
    assert!(tb_a.is_none() && tb_b.is_none() && out_a.testbench.is_none());
    assert_eq!(files(a.path()), files(b.path()));

    let (full, out, tb) = build(&apb_config(&home));
    assert!(tb.is_some());
    let full = files(full.path());
    let mut same = 0;
    for m in &out_a.modules {
        let name = m.file.file_name().unwrap().to_str().unwrap();
        let design = Design::open(&out_a.index_path).unwrap();
        let def = design.module(&m.key).unwrap().def_name().to_owned();
        if def == "base_wrap" {
            continue;
        }
        assert_eq!(
            full.get(name),
            Some(&files(a.path())[name]),
            "{def} differs with UVM"
        );
        same += 1;
    }
    assert_eq!(same, 2, "apb_slave and apb_if");
    assert!(out.testbench.is_some());
}

#[test]
fn live_and_incremental_builds_write_the_testbench() {
    let Some(home) = uvm_home() else { return };
    let cache = tempfile::tempdir().unwrap();
    let mut b = LiveBuilder::new(LiveOptions {
        config: apb_config(&home),
        cache_root: cache.path().join("live"),
        ..Default::default()
    })
    .unwrap();
    let first = b.build(&CancelToken::new()).expect("live build");
    assert_eq!(first.quality, Quality::Clean);
    let tb_path = first.testbench.clone().expect("testbench");
    assert!(tb_path.starts_with(&first.dir));
    let tb = Design::open(&first.index_path)
        .unwrap()
        .testbench()
        .unwrap()
        .unwrap();
    assert_eq!(tb.tests(), ["base_test", "override_test"]);
    // UVM sources are watched
    assert!(
        first
            .watch
            .files
            .iter()
            .any(|f| f.ends_with("src/uvm_pkg.sv"))
    );
    let again = b.build(&CancelToken::new()).unwrap();
    assert!(again.skipped);
    assert_eq!(again.testbench, Some(tb_path));

    let dir = cache.path().join("batch");
    let st = build_design_incremental(&apb_config(&home), &dir, true).unwrap();
    let tb_file = st.testbench.clone().expect("testbench");
    let bytes = std::fs::read(&tb_file).unwrap();
    let (st2, used) = build_design_incremental_reported(&apb_config(&home), &dir, true).unwrap();
    assert_eq!(used, SlangUse::Skipped);
    assert_eq!(st2.testbench.as_ref(), Some(&tb_file));
    // gc keeps it; a removed testbench makes slang run again
    assert_eq!(std::fs::read(&tb_file).unwrap(), bytes);
    std::fs::remove_file(&tb_file).unwrap();
    let (st3, used) = build_design_incremental_reported(&apb_config(&home), &dir, true).unwrap();
    assert!(matches!(used, SlangUse::Ran { .. }));
    assert_eq!(std::fs::read(st3.testbench.unwrap()).unwrap(), bytes);
}

#[test]
fn no_testbench_without_uvm() {
    if !have_slang() {
        return;
    }
    let cfg = SlangConfig {
        files: vec![root().join("tests/fixtures/hier.sv")],
        top: Some("top".into()),
        ..Default::default()
    };
    let (dir, out, tb) = build(&cfg);
    assert!(tb.is_none() && out.testbench.is_none());
    assert!(!dir.path().join(TESTBENCH_FILE).exists());
    let index = std::fs::read_to_string(&out.index_path).unwrap();
    assert!(!index.contains("testbench"), "{index}");

    let cache = tempfile::tempdir().unwrap();
    let mut b = LiveBuilder::new(LiveOptions {
        config: cfg,
        cache_root: cache.path().to_path_buf(),
        ..Default::default()
    })
    .unwrap();
    let r = b.build(&CancelToken::new()).unwrap();
    assert!(r.testbench.is_none());
    assert!(!r.dir.join(TESTBENCH_FILE).exists());
}

/// Half-edited testbench sources: never a panic, and what slang kept stays.
#[test]
fn mid_edit_testbench_never_panics_and_keeps_a_partial_tbdb() {
    let Some(home) = uvm_home() else { return };
    let dir = tempfile::tempdir().unwrap();
    for f in ["apb_if.sv", "apb_slave.sv", "tb_top.sv"] {
        std::fs::copy(fixture(f), dir.path().join(f)).unwrap();
    }
    let pkg = std::fs::read_to_string(fixture("apb_pkg.sv")).unwrap();
    let edited = dir.path().join("apb_pkg.sv");
    let mut cfg = apb_config(&home);
    cfg.files = ["apb_if.sv", "apb_slave.sv", "apb_pkg.sv", "tb_top.sv"]
        .iter()
        .map(|f| dir.path().join(f))
        .collect();
    let mut b = LiveBuilder::new(LiveOptions {
        config: cfg,
        cache_root: dir.path().join("cache"),
        ..Default::default()
    })
    .unwrap();
    let edits: Vec<String> = vec![
        // the env's connect_phase is cut off in the middle of a statement
        pkg.replacen(
            "snoop.mon.ap.connect(sb.item_imp);",
            "snoop.mon.ap.connect(sb.",
            1,
        ),
        // an unknown class in a create call
        pkg.replacen(
            "apb_scoreboard::type_id::create",
            "apb_scorebrd::type_id::create",
            1,
        ),
        // a statement half typed in build_phase
        pkg.replacen("sb = apb_scoreboard", "sb = = apb_scoreboard", 1),
        // a missing endclass
        pkg.replacen("  endclass\n\n  class apb_env", "\n  class apb_env", 1),
        // the file ends early
        pkg[..pkg.len() * 2 / 3].to_owned(),
        // garbage inside a class
        pkg.replacen("apb_agent      master;", "apb_agent master; ][ )(;", 1),
    ];
    let mut kept = 0;
    for (i, text) in edits.iter().enumerate() {
        std::fs::write(&edited, text).unwrap();
        match b.build(&CancelToken::new()) {
            Ok(r) => {
                if let Some(tb) = Design::open(&r.index_path).unwrap().testbench().unwrap() {
                    // whatever is kept resolves without panicking
                    for t in tb.tests() {
                        let _ = resolve_testbench(&tb, t);
                    }
                    if tb.class_by_name("apb_agent").is_some() {
                        kept += 1;
                    }
                }
                eprintln!("edit {i}: {:?}", r.quality);
            }
            Err(e) => eprintln!("edit {i}: {e}"),
        }
    }
    assert!(kept >= 3, "partial testbenches kept: {kept}");
}

/// T39: a `virtual class` is abstract (never a listed or default test); creating a
/// `uvm_object` (config object, sequence item; assigned or declared) is neither a child nor
/// a diagnostic, while a component created with another parent still is one.
#[test]
fn abstract_classes_and_object_creates() {
    let Some(home) = uvm_home() else { return };
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("t39_pkg.sv");
    std::fs::write(
        &pkg,
        r#"package t39_pkg;
  import uvm_pkg::*;
  `include "uvm_macros.svh"
  class t39_cfg extends uvm_object;
    `uvm_object_utils(t39_cfg)
    int n;
    function new(string name = "t39_cfg"); super.new(name); endfunction
  endclass
  class t39_item extends uvm_sequence_item;
    `uvm_object_utils(t39_item)
    function new(string name = "t39_item"); super.new(name); endfunction
  endclass
  class t39_comp extends uvm_component;
    `uvm_component_utils(t39_comp)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class t39_env extends uvm_env;
    `uvm_component_utils(t39_env)
    t39_cfg cfg;
    t39_item it;
    uvm_sequence_item gen;
    t39_comp c, orphan;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      t39_cfg local_cfg = t39_cfg::type_id::create("local_cfg");
      cfg = t39_cfg::type_id::create("cfg");
      it = t39_item::type_id::create("it");
      gen = uvm_sequence_item::type_id::create("gen");
      c = t39_comp::type_id::create("c", this);
      orphan = t39_comp::type_id::create("orphan", null);
    endfunction
  endclass
  virtual class t39_base_test extends uvm_test;
    t39_env env;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      env = t39_env::type_id::create("env", this);
    endfunction
  endclass
  class t39_test extends t39_base_test;
    `uvm_component_utils(t39_test)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
endpackage
"#,
    )
    .unwrap();
    let top = dir.path().join("t39_top.sv");
    std::fs::write(
        &top,
        "module t39_top;\n  import uvm_pkg::*;\n  import t39_pkg::*;\n  initial run_test();\nendmodule\n",
    )
    .unwrap();
    let cfg = SlangConfig {
        files: vec![pkg, top],
        top: Some("t39_top".into()),
        uvm: Some(home),
        ..Default::default()
    };
    let (_d, _out, tb) = build(&cfg);
    let tb = tb.expect("testbench");
    let abstract_of = |n: &str| tb.class(tb.class_by_name(n).unwrap()).is_abstract;
    assert!(abstract_of("t39_base_test"));
    assert!(!abstract_of("t39_test"));
    assert!(!abstract_of("t39_env"));
    assert_eq!(tb.tests(), vec!["t39_test"]);
    assert_eq!(tb.default_test(), Some("t39_test"));
    assert!(tb.class_by_name("t39_cfg").is_none());
    let env = tb.class(tb.class_by_name("t39_env").unwrap());
    let kids: Vec<&str> = env
        .children
        .iter()
        .map(|c| match c.name {
            TbName::Literal(t) => tb.string(t),
            _ => "?",
        })
        .collect();
    assert_eq!(kids, vec!["c"]);
    let diags: Vec<&str> = tb
        .diagnostics
        .iter()
        .map(|d| tb.string(d.message))
        .collect();
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert!(
        diags[0].contains("parent other than `this`") && diags[0].contains("orphan"),
        "{diags:?}"
    );
}

/// T39: the T37 review fixture (moved to `tests/fixtures/uvm_adv`): abstract base test,
/// config objects not diagnosed.
#[test]
fn uvm_adv_abstract_base_and_config_objects() {
    let Some(home) = uvm_home() else { return };
    let d = root().join("tests/fixtures/uvm_adv");
    let cfg = SlangConfig {
        files: ["adv_if.sv", "adv_dut.sv", "adv_pkg.sv", "adv_tb_top.sv"]
            .iter()
            .map(|f| d.join(f))
            .collect(),
        top: Some("adv_tb_top".into()),
        uvm: Some(home),
        ..Default::default()
    };
    let (_d, _out, tb) = build(&cfg);
    let tb = tb.expect("testbench");
    let base = tb.class(tb.class_by_name("adv_base_test").unwrap());
    assert!(base.is_abstract);
    assert!(!tb.tests().contains(&"adv_base_test"), "{:?}", tb.tests());
    assert_eq!(tb.default_test(), Some("adv_inst_test"));
    let bad: Vec<&str> = tb
        .diagnostics
        .iter()
        .map(|d| tb.string(d.message))
        .filter(|m| m.contains("adv_agent_cfg"))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}
