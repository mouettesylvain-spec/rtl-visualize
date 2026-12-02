//! T2c: incremental, parallel, cached whole-design build. Slang-backed; skips if absent.
use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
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

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

/// Tempdir with `src/` (design sources) and `cache/`.
struct Work {
    dir: tempfile::TempDir,
    files: Vec<PathBuf>,
    top: String,
}

impl Work {
    fn src(&self) -> PathBuf {
        self.dir.path().join("src")
    }
    fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }
    fn cfg(&self) -> SlangConfig {
        SlangConfig {
            files: self.files.clone(),
            top: Some(self.top.clone()),
            ..Default::default()
        }
    }
    fn run(&self, gc: bool) -> BuildStats {
        build_design_incremental(&self.cfg(), &self.cache(), gc).expect("incremental build")
    }
    fn edit(&self, file: &str, f: impl FnOnce(String) -> String) {
        let p = self.src().join(file);
        let t = std::fs::read_to_string(&p).unwrap();
        std::fs::write(&p, f(t)).unwrap();
    }
    /// file name -> bytes of every `*.rtlvdb` and index.json.
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        snapshot_dir(&self.cache())
    }
}

fn snapshot_dir(d: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.ends_with(".rtlvdb") || n == "index.json"
        })
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn mini_riscv() -> Work {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&fixtures().join("mini_riscv"), &dir.path().join("src"));
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.path().join("src"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    Work {
        dir,
        files,
        top: "rv_top".into(),
    }
}

const HIER: [(&str, &str); 3] = [
    (
        "leaf.sv",
        "module leaf #(parameter int W = 8) (input logic clk, input logic [W-1:0] d, output logic [W-1:0] q);\n  always_ff @(posedge clk) q <= d;\nendmodule\n",
    ),
    (
        "mid.sv",
        "module mid #(parameter int N = 2, parameter int W = 8) (input logic clk, input logic [W-1:0] din, output logic [W-1:0] dout);\n  logic [W-1:0] s [N+1];\n  assign s[0] = din;\n  for (genvar i = 0; i < N; i++) begin : g\n    leaf #(.W(W)) u (.clk(clk), .d(s[i]), .q(s[i+1]));\n  end\n  assign dout = s[N];\nendmodule\n",
    ),
    (
        "top.sv",
        "module top (input logic clk, input logic [15:0] a, output logic [15:0] y);\n  mid #(.N(3), .W(16)) u_mid (.clk(clk), .din(a), .dout(y));\nendmodule\n",
    ),
];

/// hier.sv split one module per file (the source hash is per file).
fn hier() -> Work {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let mut files = Vec::new();
    for (n, t) in HIER {
        std::fs::write(src.join(n), t).unwrap();
        files.push(src.join(n));
    }
    Work {
        dir,
        files,
        top: "top".into(),
    }
}

fn built_names(s: &BuildStats) -> Vec<String> {
    let mut v: Vec<String> = s
        .timings
        .iter()
        .filter(|t| !t.reused)
        .map(|t| t.def_name.clone())
        .collect();
    v.sort();
    v
}

fn key_of(s: &BuildStats, def: &str) -> ModuleKey {
    s.timings.iter().find(|t| t.def_name == def).unwrap().key
}

fn file_of(w: &Work, k: ModuleKey) -> Vec<u8> {
    std::fs::read(module_file(&w.cache(), &k)).unwrap()
}

#[test]
fn cold_then_warm_builds_nothing() {
    if !have_slang() {
        return;
    }
    for w in [hier(), mini_riscv()] {
        let cold = w.run(false);
        let n = cold.timings.len();
        assert_eq!(cold.built, n);
        assert_eq!(cold.reused, 0);
        assert!(n >= 3);
        let before = w.snapshot();
        let warm = w.run(false);
        assert_eq!((warm.built, warm.reused), (0, n));
        assert!(warm.timings.iter().all(|t| t.reused));
        assert_eq!(w.snapshot(), before, "warm run must not change any bytes");
        // stats are consistent with the files on disk and openable via Design
        for t in &warm.timings {
            assert!(module_file(&w.cache(), &t.key).exists());
        }
        let d = Design::open(&warm.index_path).unwrap();
        assert_eq!(d.roots().len(), warm.roots.len());
        assert_eq!(warm.roots[0].1, d.module(&warm.roots[0].1).unwrap().key());
    }
}

#[test]
fn leaf_body_edit_rebuilds_only_leaf_and_direct_parent() {
    if !have_slang() {
        return;
    }
    let w = mini_riscv();
    let cold = w.run(false);
    let before = w.snapshot();
    let core_key = key_of(&cold, "rv_core");
    let core_bytes = file_of(&w, core_key);
    w.edit("rv_alu.sv", |t| {
        t.replace("endmodule", "  // tweak\nendmodule")
    });
    let s = w.run(false);
    // The leaf changed, so its key changed; its direct parent embeds that key and is
    // re-emitted (documented in the T2c proposal) but keeps its own key because the
    // interface hash did not change, so grandparents and everything else are untouched.
    assert_eq!(built_names(&s), ["rv_alu", "rv_core"]);
    assert_eq!(s.reused, s.timings.len() - 2);
    assert_ne!(key_of(&s, "rv_alu"), key_of(&cold, "rv_alu"));
    assert_eq!(key_of(&s, "rv_core"), core_key, "parent key is stable");
    assert_ne!(
        file_of(&w, core_key),
        core_bytes,
        "parent embeds new leaf key"
    );
    let after = w.snapshot();
    for t in &s.timings {
        if t.reused {
            let f = format!("{}.rtlvdb", t.key.to_hex());
            assert_eq!(
                before[&f], after[&f],
                "{} must be byte-identical",
                t.def_name
            );
        }
    }
    // The design still links.
    let d = Design::open(&s.index_path).unwrap();
    let r = d.resolve("rv_top.u_core.u_alu").unwrap();
    assert!(matches!(r.target, Target::Module(k) if k == key_of(&s, "rv_alu")));
    // Re-run is a no-op again.
    assert_eq!(w.run(false).built, 0);
}

#[test]
fn leaf_interface_change_changes_parent_key() {
    if !have_slang() {
        return;
    }
    let w = hier();
    let cold = w.run(false);
    w.edit("leaf.sv", |t| {
        t.replace(
            "(parameter int W = 8)",
            "(parameter int W = 8, parameter int Z = 1)",
        )
    });
    let s = w.run(false);
    assert_eq!(built_names(&s), ["leaf", "mid", "top"]);
    assert_ne!(
        key_of(&s, "mid"),
        key_of(&cold, "mid"),
        "interface hash feeds parent key"
    );
    // body-only edit keeps the parent key (checked above); here it must differ
    Design::open(&s.index_path).unwrap();
}

#[test]
fn param_override_change_new_key_old_kept_until_gc() {
    if !have_slang() {
        return;
    }
    let w = hier();
    let cold = w.run(false);
    let old_mid = key_of(&cold, "mid");
    w.edit("top.sv", |t| t.replace(".N(3)", ".N(4)"));
    let s = w.run(false);
    let new_mid = key_of(&s, "mid");
    assert_ne!(new_mid, old_mid);
    assert_eq!(built_names(&s), ["mid", "top"]);
    assert!(
        s.timings
            .iter()
            .find(|t| t.def_name == "leaf")
            .unwrap()
            .reused
    );
    assert!(
        module_file(&w.cache(), &old_mid).exists(),
        "old kept until gc"
    );
    assert_eq!(s.gc_removed, 0);
    // gc run (nothing to build) removes exactly the unreferenced files
    let g = w.run(true);
    assert_eq!(g.built, 0);
    assert_eq!(g.gc_removed, 2, "old mid and old top");
    assert!(!module_file(&w.cache(), &old_mid).exists());
    assert!(module_file(&w.cache(), &new_mid).exists());
    assert_eq!(w.snapshot().len(), 3 + 1, "3 modules + index.json");
    assert_eq!(w.run(false).built, 0);
}

#[test]
fn corrupted_cache_file_is_rebuilt() {
    if !have_slang() {
        return;
    }
    let w = hier();
    let cold = w.run(false);
    let before = w.snapshot();
    for how in ["truncate", "garbage", "delete"] {
        let p = module_file(&w.cache(), &key_of(&cold, "mid"));
        match how {
            "truncate" => std::fs::write(&p, b"").unwrap(),
            "garbage" => std::fs::write(&p, b"not a database at all, definitely").unwrap(),
            _ => std::fs::remove_file(&p).unwrap(),
        }
        let s = w.run(false);
        assert_eq!(built_names(&s), ["mid"], "{how}");
        assert_eq!(w.snapshot(), before, "{how}: rebuild is byte-identical");
    }
}

#[test]
fn slang_version_change_rebuilds_everything() {
    if !have_slang() {
        return;
    }
    let w = mini_riscv();
    let mut ast = SlangRunner::locate()
        .unwrap()
        .run_ast_json(&w.cfg())
        .unwrap();
    let opts = IncrOptions::default();
    let a = build_design_incremental_from_ast(&ast, &w.cache(), &opts).unwrap();
    let n = a.timings.len();
    assert_eq!(a.built, n);
    let b = build_design_incremental_from_ast(&ast, &w.cache(), &opts).unwrap();
    assert_eq!(b.built, 0);
    ast.slang_version = format!("{}-other", ast.slang_version);
    let c = build_design_incremental_from_ast(&ast, &w.cache(), &opts).unwrap();
    assert_eq!((c.built, c.reused), (n, 0));
    let d = build_design_incremental_from_ast(&ast, &w.cache(), &opts).unwrap();
    assert_eq!(d.built, 0);
}

#[test]
fn parallel_equals_serial_byte_identical() {
    if !have_slang() {
        return;
    }
    let w = mini_riscv();
    let ast = SlangRunner::locate()
        .unwrap()
        .run_ast_json(&w.cfg())
        .unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sa = build_design_incremental_from_ast(
        &ast,
        a.path(),
        &IncrOptions {
            threads: Some(1),
            ..Default::default()
        },
    )
    .unwrap();
    let sb = build_design_incremental_from_ast(
        &ast,
        b.path(),
        &IncrOptions {
            threads: Some(8),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(snapshot_dir(a.path()), snapshot_dir(b.path()));
    let ka: Vec<_> = sa.timings.iter().map(|t| t.key).collect();
    let kb: Vec<_> = sb.timings.iter().map(|t| t.key).collect();
    assert_eq!(ka, kb);
    // Also identical to the non-incremental T2b path.
    let c = tempfile::tempdir().unwrap();
    build_design_from_ast(&ast, c.path()).unwrap();
    assert_eq!(snapshot_dir(a.path()), snapshot_dir(c.path()));
}

#[test]
fn concurrent_runs_on_one_cache_are_safe() {
    if !have_slang() {
        return;
    }
    let w = mini_riscv();
    let reference = {
        let d = tempfile::tempdir().unwrap();
        build_design_incremental(&w.cfg(), d.path(), false).unwrap();
        snapshot_dir(d.path())
    };
    let cfg = w.cfg();
    let cache = w.cache();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let (cfg, cache) = (cfg.clone(), cache.clone());
            std::thread::spawn(move || build_design_incremental(&cfg, &cache, false).unwrap())
        })
        .collect();
    for h in handles {
        let s = h.join().unwrap();
        Design::open(&s.index_path).unwrap();
    }
    assert_eq!(w.snapshot(), reference);
    let s = w.run(false);
    assert_eq!(s.built, 0, "cache left consistent by the racing runs");
    // No stray temp files.
    let strays = std::fs::read_dir(w.cache())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        })
        .count();
    assert_eq!(strays, 0);
}

#[test]
fn stats_cover_every_module_with_timings() {
    if !have_slang() {
        return;
    }
    let w = mini_riscv();
    let d = discover(&w.cfg()).unwrap();
    let s = w.run(false);
    assert_eq!(s.timings.len(), d.modules.len());
    assert_eq!(s.built + s.reused, s.timings.len());
    for (t, m) in s.timings.iter().zip(&d.modules) {
        assert_eq!(t.def_name, m.def_name);
        assert_eq!(t.params, m.params);
    }
    assert!(s.total >= s.timings.iter().map(|t| t.duration).max().unwrap());
}
