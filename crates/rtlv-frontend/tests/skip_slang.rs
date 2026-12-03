//! T10: an unchanged rebuild skips slang; anything slang reads invalidates; edits to
//! packages and headers never leave stale modules. Slang-backed; skips if absent.
use rtlv_db::*;
use rtlv_frontend::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

struct Work {
    dir: tempfile::TempDir,
    cfg: SlangConfig,
}

impl Work {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let w = Work {
            dir,
            cfg: SlangConfig {
                top: Some("top".into()),
                ..Default::default()
            },
        };
        for (n, t) in files {
            w.write(n, t);
        }
        w
    }
    /// Headers are only trusted once they are a little old (see `inputs.rs`).
    fn settle(self) -> Self {
        std::thread::sleep(Duration::from_millis(2100));
        self
    }
    fn path(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }
    fn write(&self, n: &str, t: &str) {
        let p = self.path(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    fn cache(&self) -> PathBuf {
        self.path("cache")
    }
    fn run(&self) -> (BuildStats, SlangUse) {
        build_design_incremental_reported(&self.cfg, &self.cache(), false).expect("build")
    }
    fn assert_skips(&self) -> BuildStats {
        let (s, u) = self.run();
        assert_eq!(u, SlangUse::Skipped);
        assert_eq!((s.built, s.reused), (0, s.timings.len()));
        s
    }
    fn assert_runs_and_caches(&self, why: &str) -> BuildStats {
        let (s, u) = self.run();
        let SlangUse::Ran { reason, not_cached } = u else {
            panic!("slang was skipped, expected a run because of {why}");
        };
        assert!(reason.contains(why), "{reason} / {why}");
        assert_eq!(not_cached, None);
        s
    }
    /// Width of net `net` in module `def`.
    fn width(&self, s: &BuildStats, def: &str, net: &str) -> u32 {
        let d = Design::open(&s.index_path).unwrap();
        let db = d.module(&key(s, def)).unwrap();
        db.nets
            .iter()
            .find(|n| db.string(n.name) == net)
            .unwrap_or_else(|| panic!("no net {net}"))
            .width
    }
}

fn key(s: &BuildStats, def: &str) -> ModuleKey {
    s.timings.iter().find(|t| t.def_name == def).unwrap().key
}

fn built(s: &BuildStats) -> Vec<&str> {
    let mut v: Vec<&str> = s
        .timings
        .iter()
        .filter(|t| !t.reused)
        .map(|t| t.def_name.as_str())
        .collect();
    v.sort();
    v
}

const PKG: &str = "package pk;\n  typedef logic [7:0] word_t;\nendpackage\n";
const LEAF: &str = "module leaf (input logic a, output logic y);
  pk::word_t scratch;
  `include \"body.svh\"
  assign y = a;
endmodule
";
const TOP: &str = "module top (input logic a, output logic y);
  leaf u (.a(a), .y(y));
endmodule
";

/// package + header in `inc2`, searched after the (initially empty) `inc1`.
fn design() -> Work {
    let mut w = Work::new(&[
        ("pkg.sv", PKG),
        ("rtl/leaf.sv", LEAF),
        ("rtl/top.sv", TOP),
        ("inc2/body.svh", "logic [3:0] extra;\n"),
        ("inc1/.keep", ""),
    ]);
    w.cfg.files = ["pkg.sv", "rtl/leaf.sv", "rtl/top.sv"]
        .map(|n| w.path(n))
        .to_vec();
    w.cfg.incdirs = vec![w.path("inc1"), w.path("inc2")];
    w.settle()
}

#[test]
fn unchanged_rebuild_skips_slang() {
    if !have_slang() {
        return;
    }
    let w = design();
    let cold = w.assert_runs_and_caches("manifest");
    let index = std::fs::read(&cold.index_path).unwrap();
    for _ in 0..2 {
        let warm = w.assert_skips();
        assert_eq!(warm.roots, cold.roots);
        let a: Vec<_> = cold.timings.iter().map(|t| (&t.def_name, t.key)).collect();
        let b: Vec<_> = warm.timings.iter().map(|t| (&t.def_name, t.key)).collect();
        assert_eq!(a, b);
        assert_eq!(std::fs::read(&warm.index_path).unwrap(), index);
    }
    // an unrelated new file does not matter
    w.write("rtl/notes.txt", "x");
    w.assert_skips();
}

#[test]
fn package_used_only_in_net_declarations_is_not_stale() {
    if !have_slang() {
        return;
    }
    let w = design();
    let cold = w.assert_runs_and_caches("manifest");
    assert_eq!(w.width(&cold, "leaf", "scratch"), 8);
    w.write("pkg.sv", &PKG.replace("[7:0]", "[15:0]"));
    let s = w.assert_runs_and_caches("pkg.sv");
    assert_eq!(w.width(&s, "leaf", "scratch"), 16);
    // neither key covers the package, only the file content differs
    assert_eq!(key(&s, "leaf"), key(&cold, "leaf"));
    assert_eq!(built(&s), ["leaf"]);
    w.assert_skips();
}

#[test]
fn header_edit_is_not_stale() {
    if !have_slang() {
        return;
    }
    let w = design();
    let cold = w.assert_runs_and_caches("manifest");
    assert_eq!(w.width(&cold, "leaf", "extra"), 4);
    w.write("inc2/body.svh", "logic [5:0] extra;\n");
    let s = w.assert_runs_and_caches("body.svh");
    assert_eq!(w.width(&s, "leaf", "extra"), 6);
    assert_eq!(built(&s), ["leaf"]);
    w.assert_skips();
}

#[test]
fn package_change_of_a_port_width_reaches_the_parent() {
    if !have_slang() {
        return;
    }
    let mut w = Work::new(&[
        ("pkg.sv", PKG),
        (
            "m.sv",
            "module leaf (input pk::word_t d); endmodule\nmodule top; logic [31:0] x; leaf u (.d(x[7:0])); endmodule\n",
        ),
    ]);
    w.cfg.files = vec![w.path("pkg.sv"), w.path("m.sv")];
    let cold = w.assert_runs_and_caches("manifest");
    w.write("pkg.sv", &PKG.replace("[7:0]", "[8:0]"));
    let s = w.assert_runs_and_caches("pkg.sv");
    assert_eq!(w.width(&s, "leaf", "d"), 9);
    assert_ne!(key(&s, "top"), key(&cold, "top"), "interface hash changed");
}

#[test]
fn new_files_shadowing_an_include_are_noticed() {
    if !have_slang() {
        return;
    }
    // earlier -I directory, then the directory of the including file
    for (shadow, width) in [("inc1/body.svh", 11), ("rtl/body.svh", 12)] {
        let w = design();
        w.assert_runs_and_caches("manifest");
        w.assert_skips();
        w.write(shadow, &format!("logic [{}:0] extra;\n", width - 1));
        std::thread::sleep(Duration::from_millis(2100));
        let s = w.assert_runs_and_caches("body.svh");
        assert_eq!(w.width(&s, "leaf", "extra"), width, "{shadow}");
        w.assert_skips();
    }
}

#[cfg(unix)]
#[test]
fn retargeted_header_symlink_is_noticed() {
    if !have_slang() {
        return;
    }
    let mut w = Work::new(&[
        ("a.svh", "logic [1:0] s;\n"),
        ("b.svh", "logic [2:0] s;\n"),
        ("top.sv", "module top;\n`include \"h.svh\"\nendmodule\n"),
    ]);
    std::os::unix::fs::symlink("a.svh", w.path("h.svh")).unwrap();
    w.cfg.files = vec![w.path("top.sv")];
    let w = w.settle();
    w.assert_runs_and_caches("manifest");
    w.assert_skips();
    std::fs::remove_file(w.path("h.svh")).unwrap();
    std::os::unix::fs::symlink("b.svh", w.path("h.svh")).unwrap();
    std::thread::sleep(Duration::from_millis(2100));
    let s = w.assert_runs_and_caches("h.svh");
    assert_eq!(w.width(&s, "top", "s"), 3);
}

#[test]
fn filelists_arguments_and_library_directories_are_inputs() {
    if !have_slang() {
        return;
    }
    let mut w = Work::new(&[
        ("lib/other.sv", "module other; endmodule\n"),
        (
            "top.sv",
            "module top;\n  logic [`W-1:0] s;\n  missing u ();\nendmodule\n",
        ),
        ("inner.f", "// widths\n+define+W=3\ntop.sv\n"),
        ("outer.f", "# outer\n-F inner.f\n"),
    ]);
    w.cfg.filelists = vec![w.path("outer.f")];
    // `outer.f` is read with paths relative to the working directory: use `-F`
    let outer = w.path("outer.f").to_str().unwrap().to_owned();
    let lib = w.path("lib").to_str().unwrap().to_owned();
    w.cfg.filelists.clear();
    w.cfg.extra_args = ["-F", &outer, "-y", &lib, "-Y", ".sv"]
        .map(String::from)
        .to_vec();
    let w = w.settle();
    let cold = w.assert_runs_and_caches("manifest");
    assert_eq!(w.width(&cold, "top", "s"), 3);
    w.assert_skips();

    w.write("inner.f", "+define+W=5\ntop.sv\n");
    let s = w.assert_runs_and_caches("inner.f");
    assert_eq!(w.width(&s, "top", "s"), 5);
    w.assert_skips();

    // a new library file defines the missing module
    w.write("lib/missing.sv", "module missing; endmodule\n");
    std::thread::sleep(Duration::from_millis(2100));
    let s = w.assert_runs_and_caches("library directory");
    assert!(s.timings.iter().any(|t| t.def_name == "missing"));
    w.assert_skips();

    let mut w = w;
    w.cfg.defines.push(("UNUSED".into(), None));
    w.assert_runs_and_caches("arguments");
    w.assert_skips();
}

#[test]
fn damaged_cache_or_manifest_runs_slang() {
    if !have_slang() {
        return;
    }
    let w = design();
    let cold = w.assert_runs_and_caches("manifest");
    std::fs::write(module_file(&w.cache(), &key(&cold, "leaf")), b"junk").unwrap();
    let s = w.assert_runs_and_caches("missing or altered");
    assert_eq!(built(&s), ["leaf"]);
    w.assert_skips();
    std::fs::write(w.cache().join("slang-inputs.json"), b"{").unwrap();
    let s = w.assert_runs_and_caches("manifest");
    assert_eq!(s.built, 0);
}

#[test]
fn doubtful_inputs_are_never_cached() {
    if !have_slang() {
        return;
    }
    let not_cached = |w: &Work| -> String {
        let (_, u) = w.run();
        match u {
            SlangUse::Ran {
                not_cached: Some(e),
                ..
            } => e,
            other => panic!("expected an uncacheable run, got {other:?}"),
        }
    };
    // computed include
    let mut w = Work::new(&[
        ("h.svh", ""),
        (
            "top.sv",
            "`define H \"h.svh\"\nmodule top;\n`include `H\nendmodule\n",
        ),
    ]);
    w.cfg.files = vec![w.path("top.sv")];
    let w = w.settle();
    assert!(not_cached(&w).contains("computed"));
    assert!(not_cached(&w).contains("computed"));
    // file pattern: a new match would go unnoticed
    let mut w = Work::new(&[("top.sv", "module top; endmodule\n")]);
    w.cfg.files = vec![w.path("*.sv")];
    assert!(not_cached(&w).contains("pattern"));
    // a header that appeared moments ago may have changed while slang ran
    let mut w = Work::new(&[("top.sv", "module top;\n`include \"h.svh\"\nendmodule\n")]);
    w.cfg.files = vec![w.path("top.sv")];
    w.write("h.svh", "");
    assert!(not_cached(&w).contains("just now"));
    let w = w.settle();
    w.assert_runs_and_caches("manifest");
    w.assert_skips();
}

#[test]
fn gc_works_without_running_slang() {
    if !have_slang() {
        return;
    }
    let w = design();
    w.assert_runs_and_caches("manifest");
    let stray = w.cache().join(format!("{}.rtlvdb", "0".repeat(64)));
    std::fs::write(&stray, b"x").unwrap();
    let (s, u) = build_design_incremental_reported(&w.cfg, &w.cache(), true).unwrap();
    assert_eq!(u, SlangUse::Skipped);
    assert_eq!(s.gc_removed, 1);
    assert!(!Path::new(&stray).exists());
}
