//! `rtlv uvm-tree` goldens on the `uvm_apb` fixture, both tests, with and without the T36
//! topology dumps. Skips without slang or `RTLV_UVM_HOME`.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use assert_cmd::Command;
use predicates::prelude::*;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/uvm_apb")
}

/// The fixture built once per test binary (with UVM), or `None` to skip.
fn cache() -> Option<&'static Path> {
    static DIR: OnceLock<Option<tempfile::TempDir>> = OnceLock::new();
    DIR.get_or_init(|| {
        if rtlv_frontend::SlangRunner::locate().is_err() {
            eprintln!("SKIP: slang not available");
            return None;
        }
        let Some(uvm) = std::env::var_os("RTLV_UVM_HOME") else {
            eprintln!("SKIP: RTLV_UVM_HOME not set");
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        let f = fixture();
        let mut cmd = Command::cargo_bin("rtlv").unwrap();
        cmd.arg("build");
        for n in ["apb_if.sv", "apb_slave.sv", "apb_pkg.sv", "tb_top.sv"] {
            cmd.arg(f.join(n));
        }
        cmd.args(["--top", "tb_top", "--uvm"])
            .arg(uvm)
            .arg("--cache")
            .arg(dir.path())
            .assert()
            .success();
        Some(dir)
    })
    .as_ref()
    .map(|d| d.path())
}

fn tree(args: &[&str]) -> Option<String> {
    let dir = cache()?;
    let out = Command::cargo_bin("rtlv")
        .unwrap()
        .arg("uvm-tree")
        .arg(dir)
        .args(args)
        .current_dir(fixture())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(String::from_utf8(out.stdout).unwrap())
}

#[test]
fn base_test_static() {
    let Some(t) = tree(&[]) else { return };
    assert!(t.starts_with("test base_test"), "the default test");
    let named = tree(&["--test", "base_test"]).unwrap();
    assert_eq!(
        t.lines().skip(1).collect::<Vec<_>>(),
        named.lines().skip(1).collect::<Vec<_>>()
    );
    insta::assert_snapshot!(t);
}

#[test]
fn override_test_static() {
    let Some(t) = tree(&["--test", "override_test"]) else {
        return;
    };
    assert!(t.contains("drv  apb_err_driver  DRV"));
    insta::assert_snapshot!(t);
}

#[test]
fn base_test_with_dump() {
    let Some(t) = tree(&["--topology", "topology_base_test.json"]) else {
        return;
    };
    assert!(t.contains("0 difference(s)"), "{t}");
    insta::assert_snapshot!(t);
}

#[test]
fn override_test_with_dump() {
    let Some(t) = tree(&[
        "--test",
        "override_test",
        "--topology",
        "topology_override_test.json",
    ]) else {
        return;
    };
    assert!(t.contains("0 difference(s)"), "{t}");
    insta::assert_snapshot!(t);
}

#[test]
fn base_test_with_mismatching_dump() {
    let Some(t) = tree(&["--topology", "topology_mismatch.json"]) else {
        return;
    };
    for want in [
        "[sim only]",
        "[static only]",
        "[sim class apb_strict_scoreboard]",
    ] {
        assert!(t.contains(want), "{want}\n{t}");
    }
    insta::assert_snapshot!(t);
}

#[test]
fn dump_alone_and_errors() {
    let Some(dir) = cache() else { return };
    // a design without a testbench: the dump alone
    let plain = tempfile::tempdir().unwrap();
    let sv = plain.path().join("m.sv");
    std::fs::write(&sv, "module m; endmodule\n").unwrap();
    Command::cargo_bin("rtlv")
        .unwrap()
        .arg("build")
        .arg(&sv)
        .args(["--top", "m", "--cache"])
        .arg(plain.path().join("db"))
        .assert()
        .success();
    let out = Command::cargo_bin("rtlv")
        .unwrap()
        .arg("uvm-tree")
        .arg(plain.path().join("db"))
        .arg("--topology")
        .arg(fixture().join("topology_override_test.json"))
        .output()
        .unwrap();
    assert!(out.status.success());
    let t = String::from_utf8(out.stdout).unwrap();
    assert!(t.starts_with("test override_test (simulator dump)"), "{t}");
    insta::assert_snapshot!("dump_alone", t);
    Command::cargo_bin("rtlv")
        .unwrap()
        .arg("uvm-tree")
        .arg(plain.path().join("db"))
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no UVM testbench"));
    Command::cargo_bin("rtlv")
        .unwrap()
        .arg("uvm-tree")
        .arg(dir)
        .args(["--test", "nope"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("base_test, override_test"));
    Command::cargo_bin("rtlv")
        .unwrap()
        .arg("uvm-tree")
        .arg(dir)
        .args(["--topology", "/no/such.json"])
        .assert()
        .code(1);
    Command::cargo_bin("rtlv")
        .unwrap()
        .args(["uvm-tree", "--bogus"])
        .assert()
        .code(2);
}

// ------------------------------------------------------------ T41: uvm_adv, issues, texts

fn adv_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/uvm_adv")
}

/// The `uvm_adv` review fixture built once per test binary, or `None` to skip.
fn adv_cache() -> Option<&'static Path> {
    static DIR: OnceLock<Option<tempfile::TempDir>> = OnceLock::new();
    DIR.get_or_init(|| {
        cache()?;
        let uvm = std::env::var_os("RTLV_UVM_HOME")?;
        let dir = tempfile::tempdir().unwrap();
        let f = adv_fixture();
        let mut cmd = Command::cargo_bin("rtlv").unwrap();
        cmd.arg("build");
        for n in ["adv_if.sv", "adv_dut.sv", "adv_pkg.sv", "adv_tb_top.sv"] {
            cmd.arg(f.join(n));
        }
        cmd.args(["--top", "adv_tb_top", "--uvm"])
            .arg(uvm)
            .arg("--cache")
            .arg(dir.path())
            .assert()
            .success();
        Some(dir)
    })
    .as_ref()
    .map(|d| d.path())
}

fn uvm_tree(dir: &Path, cwd: &Path, args: &[&str]) -> String {
    let out = Command::cargo_bin("rtlv")
        .unwrap()
        .arg("uvm-tree")
        .arg(dir)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn adv_default_test_is_concrete_and_texts_are_verbatim() {
    let Some(dir) = adv_cache() else { return };
    let t = uvm_tree(dir, &adv_fixture(), &[]);
    // abstract adv_base_test is never the default (ADR-0013 "Amended after T37")
    assert!(
        t.starts_with("test adv_inst_test (first concrete test class)"),
        "{t}"
    );
    // status texts are complete phrases, printed as they are (no "[if only if ...]")
    assert!(t.contains("[only if cfg.is_active == UVM_ACTIVE]"), "{t}");
    assert!(t.contains("[loop over i, count unknown]"), "{t}");
    assert!(!t.contains("[if "), "{t}");
    // TbDb diagnostics and resolution issues, with their source line
    assert!(t.contains("\nissues:\n"), "{t}");
    insta::assert_snapshot!(t);
}

#[test]
fn adv_test_with_dump() {
    let Some(dir) = adv_cache() else { return };
    let t = uvm_tree(
        dir,
        &adv_fixture(),
        &["--test", "adv_test", "--topology", "topology_adv_test.json"],
    );
    assert!(t.contains("0 difference(s)"), "{t}");
    // natural order: lane_1_2 after lane_0_10 would be wrong only with 10+; here 0_0 .. 1_2
    let lanes: Vec<&str> = t
        .lines()
        .filter_map(|l| l.trim_start().split("  ").next())
        .filter(|n| n.starts_with("lane_"))
        .collect();
    assert_eq!(
        lanes,
        [
            "lane_0_0", "lane_0_1", "lane_0_2", "lane_1_0", "lane_1_1", "lane_1_2"
        ]
    );
    insta::assert_snapshot!(t);
}

#[test]
fn testbench_diagnostics_and_natural_order() {
    let Some(_) = cache() else { return };
    let uvm = std::env::var_os("RTLV_UVM_HOME").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let sv = dir.path().join("tb.sv");
    std::fs::write(&sv, DIAG_TB).unwrap();
    Command::cargo_bin("rtlv")
        .unwrap()
        .arg("build")
        .arg(&sv)
        .args(["--top", "d_top", "--uvm"])
        .arg(uvm)
        .arg("--cache")
        .arg(dir.path().join("db"))
        .assert()
        .success();
    let t = uvm_tree(&dir.path().join("db"), dir.path(), &[]);
    let agents: Vec<&str> = t
        .lines()
        .filter_map(|l| l.trim_start().split("  ").next())
        .filter(|n| n.starts_with("agt_"))
        .collect();
    assert_eq!(agents, ["agt_1", "agt_2", "agt_10"], "{t}");
    assert!(
        t.contains(
            "issues:\n  testbench: component created with a parent other than `this`; not \
             shown: stray = d_drv::type_id::create(\"stray\", agt_1)  (tb.sv:"
        ),
        "{t}"
    );
}

/// A testbench with a component created with another parent (a TbDb diagnostic without a
/// component), an abstract base test and children whose names need a natural sort.
pub const DIAG_TB: &str = r#"`include "uvm_macros.svh"
package d_pkg;
  import uvm_pkg::*;
  class d_drv extends uvm_driver;
    `uvm_component_utils(d_drv)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class d_agent extends uvm_agent;
    `uvm_component_utils(d_agent)
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class d_env extends uvm_env;
    `uvm_component_utils(d_env)
    d_agent agt_2, agt_10, agt_1;
    d_drv stray;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      agt_10 = d_agent::type_id::create("agt_10", this);
      agt_2 = d_agent::type_id::create("agt_2", this);
      agt_1 = d_agent::type_id::create("agt_1", this);
      stray = d_drv::type_id::create("stray", agt_1);
    endfunction
  endclass
  virtual class d_base_test extends uvm_test;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
  endclass
  class d_test extends d_base_test;
    `uvm_component_utils(d_test)
    d_env env;
    function new(string name, uvm_component parent); super.new(name, parent); endfunction
    function void build_phase(uvm_phase phase);
      env = d_env::type_id::create("env", this);
    endfunction
  endclass
endpackage
module d_top;
  import uvm_pkg::*;
  initial run_test();
endmodule
"#;
