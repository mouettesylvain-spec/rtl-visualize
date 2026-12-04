//! CLI integration tests. Slang-backed ones skip when slang is not installed.
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn have_slang() -> bool {
    if rtlv_frontend::SlangRunner::locate().is_err() {
        eprintln!("SKIP: slang not available");
        return false;
    }
    true
}

fn rtlv() -> Command {
    Command::cargo_bin("rtlv").unwrap()
}

#[test]
fn help_and_usage_errors() {
    rtlv()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("inspect"));
    rtlv()
        .assert()
        .code(2)
        .stderr(predicate::str::contains("missing command"));
    rtlv().arg("frobnicate").assert().code(2);
    rtlv()
        .args(["build", "a.sv"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--top"));
    rtlv().args(["inspect"]).assert().code(2);
}

#[test]
fn build_then_inspect_hier() {
    if !have_slang() {
        return;
    }
    let cache = tempfile::tempdir().unwrap();
    let hier = fixtures().join("hier.sv");
    let out = rtlv()
        .args(["build"])
        .arg(&hier)
        .args(["--top", "top", "--cache"])
        .arg(cache.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("built 3 modules, reused 0"))
        .get_output()
        .stdout
        .clone();
    assert!(String::from_utf8_lossy(&out).contains("root top"));
    // second run is fully incremental
    rtlv()
        .args(["build"])
        .arg(&hier)
        .args(["--top", "top", "--cache"])
        .arg(cache.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("built 0 modules, reused 3"));
    // inspect roots
    rtlv()
        .arg("inspect")
        .arg(cache.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("module top"))
        .stdout(predicate::str::contains("u_mid : mid"));
    // inspect an instance: resolved params and ports
    rtlv()
        .arg("inspect")
        .arg(cache.path())
        .arg("top.u_mid")
        .assert()
        .success()
        .stdout(predicate::str::contains("N = 3  (override)"))
        .stdout(predicate::str::contains("W = 16"))
        .stdout(predicate::str::contains("input  din [16]"));
    // unknown path
    rtlv()
        .arg("inspect")
        .arg(cache.path())
        .arg("top.nope")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("cannot resolve"));
}

#[test]
fn build_nonexistent_file() {
    let cache = tempfile::tempdir().unwrap();
    rtlv()
        .args(["build", "/definitely/not/here.sv", "--top", "t", "--cache"])
        .arg(cache.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no such file"));
}

#[test]
fn build_missing_slang() {
    let cache = tempfile::tempdir().unwrap();
    rtlv()
        .env("RTLV_SLANG", "/nonexistent/slang")
        .args(["build"])
        .arg(fixtures().join("hier.sv"))
        .args(["--top", "top", "--cache"])
        .arg(cache.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("slang was not found"))
        .stderr(predicate::str::contains("RTLV_SLANG"));
}

/// A helper that cannot be used is stood in for by stock slang, and `build` says so.
#[cfg(unix)]
#[test]
fn build_says_when_stock_slang_stands_in_for_the_helper() {
    if !have_slang() {
        return;
    }
    let build = |helper: &str, cache: &Path| {
        rtlv()
            .env("RTLV_SLANG_HELPER", helper)
            .arg("build")
            .arg(fixtures().join("hier.sv"))
            .args(["--top", "top", "--cache"])
            .arg(cache)
            .assert()
            .success()
    };
    let cache = tempfile::tempdir().unwrap();
    let said = || predicate::str::contains("rtlv: ").and(predicate::str::contains("/bin/false"));
    build("/bin/false", cache.path())
        .stdout(predicate::str::contains("built 3 modules"))
        .stderr(said());
    // also when nothing has to be built
    build("/bin/false", cache.path())
        .stdout(predicate::str::contains("built 0 modules, reused 3"))
        .stderr(said());
    // stock slang asked for: nothing to remark on
    let cache = tempfile::tempdir().unwrap();
    build("off", cache.path()).stderr("");
}

#[test]
fn build_reports_slang_diagnostics() {
    if !have_slang() {
        return;
    }
    let cache = tempfile::tempdir().unwrap();
    rtlv()
        .args(["build"])
        .arg(fixtures().join("errors/syntax_bad_token.sv"))
        .args(["--top", "bad", "--cache"])
        .arg(cache.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("diagnostic"));
}

#[test]
fn inspect_missing_design() {
    let d = tempfile::tempdir().unwrap();
    rtlv()
        .arg("inspect")
        .arg(d.path())
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no design"));
    rtlv()
        .arg("inspect")
        .arg("/nonexistent/dir")
        .assert()
        .code(1);
}

#[test]
fn view_without_app_binary_fails_cleanly() {
    rtlv()
        .env("RTLV_APP", "/nonexistent/rtlv-app")
        .args(["view", "x"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("cannot launch"));
}
