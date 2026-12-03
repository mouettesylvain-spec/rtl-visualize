//! T10: `parameter type` bound to packed structs must not leak slang's per-run ids into
//! parameters, keys or DB bytes. Slang-backed; skips if absent.
use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

const PKG: &str = "package tp_pkg;
  typedef logic [3:0] nib_t;
  typedef struct packed { nib_t hi; nib_t lo; } pair_t;
endpackage
";

const RTL: &str = "module tp_leaf #(parameter type T = logic) (input T d, output T q);
  T hold;
  assign hold = d;
  assign q = hold;
endmodule
module tp_mid #(parameter type T = logic) (input T d, output T q);
  typedef struct packed { T x; logic y; } box_t;
  box_t i, o;
  assign i.x = d;
  assign i.y = 1'b0;
  assign q = o.x;
  tp_leaf #(.T(T)) u (.d(d), .q());
  tp_leaf #(.T(box_t)) u_box (.d(i), .q(o));
endmodule
module tp_wrap #(parameter int W = 1) (input logic [W-1:0] d, output logic [W-1:0] q);
  typedef struct packed { logic [W-1:0] data; } data_t;
  data_t i, o;
  assign i.data = d;
  assign q = o.data;
  tp_leaf #(.T(data_t)) u (.d(i), .q(o));
endmodule
module tp_top;
  typedef struct packed { tp_pkg::pair_t p; logic v; } req_t;
  req_t a, b;
  tp_pkg::pair_t c, e;
  logic [2:0] x, y;
  logic [4:0] z, w;
  tp_mid #(.T(req_t)) u_req (.d(a), .q(b));
  tp_mid #(.T(tp_pkg::pair_t)) u_pair (.d(c), .q(e));
  tp_leaf #(.T(tp_pkg::pair_t)) u_direct (.d(c), .q());
  tp_wrap #(.W(3)) u_w3 (.d(x), .q(y));
  tp_wrap #(.W(5)) u_w5 (.d(z), .q(w));
endmodule
";

struct Src {
    dir: tempfile::TempDir,
}

impl Src {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let s = Src { dir };
        s.write("noise.sv", "package tp_noise;\nendpackage\n");
        s.write("pkg.sv", PKG);
        s.write("rtl.sv", RTL);
        s
    }
    fn path(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }
    fn write(&self, n: &str, t: &str) {
        std::fs::write(self.path(n), t).unwrap();
    }
    fn cfg(&self) -> SlangConfig {
        SlangConfig {
            files: ["noise.sv", "pkg.sv", "rtl.sv"]
                .map(|n| self.path(n))
                .to_vec(),
            top: Some("tp_top".into()),
            ..Default::default()
        }
    }
    fn build(&self, cache: &Path) -> BuildStats {
        build_design_incremental(&self.cfg(), cache, false).expect("build")
    }
    /// Raw slang AST JSON text.
    fn ast_text(&self) -> String {
        let out = self.path("ast.json");
        let r = SlangRunner::locate().unwrap();
        let st = std::process::Command::new(&r.path)
            .args(self.cfg().argv(&out))
            .output()
            .unwrap();
        assert!(st.status.success());
        std::fs::read_to_string(out).unwrap()
    }
}

/// Relocate every slang address (declarations and references alike), as a run with a
/// different memory layout would; reverses their relative order too.
fn relocate(json: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    for c in json.chars().chain(['\0']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if digits.len() >= 12 {
            let v: u64 = digits.parse().unwrap();
            out += &(999_999_999_999_999 - v).to_string();
        } else {
            out += &digits;
        }
        digits.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

fn parse(json: &str) -> AstJson {
    let mut a: AstJson = serde_json::from_str(json).unwrap();
    a.slang_version = "test".into();
    a
}

fn snapshot(d: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn param<'a>(t: &'a ModuleTiming, name: &str) -> &'a str {
    &t.params.iter().find(|p| p.0 == name).unwrap().1
}

fn specs<'a>(s: &'a BuildStats, def: &str) -> Vec<&'a ModuleTiming> {
    s.timings.iter().filter(|t| t.def_name == def).collect()
}

/// Has a `<long number> name` reference or a `$<n>` counter.
fn has_run_id(s: &str) -> bool {
    let addr = s
        .match_indices(' ')
        .any(|(i, _)| s[..i].bytes().rev().take_while(u8::is_ascii_digit).count() >= 10);
    let counter = s
        .match_indices('$')
        .any(|(i, _)| s[i + 1..].starts_with(|c: char| c.is_ascii_digit()));
    addr || counter
}

#[test]
fn relocated_addresses_give_identical_keys_and_bytes() {
    if !have_slang() {
        return;
    }
    let src = Src::new();
    let text = src.ast_text();
    let moved = relocate(&text);
    assert_ne!(text, moved);
    let (a, b) = (parse(&text), parse(&moved));
    let opts = IncrOptions::default();
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let sa = build_design_incremental_from_ast(&a, da.path(), &opts).unwrap();
    let sb = build_design_incremental_from_ast(&b, db.path(), &opts).unwrap();
    assert_eq!(sa.roots, sb.roots);
    assert_eq!(snapshot(da.path()), snapshot(db.path()));
    // second "run" on the first cache builds nothing
    let again = build_design_incremental_from_ast(&b, da.path(), &opts).unwrap();
    assert_eq!((again.built, again.reused), (0, sa.timings.len()));
    assert_eq!(snapshot(da.path()), snapshot(db.path()));
}

#[test]
fn unchanged_rebuild_builds_nothing() {
    if !have_slang() {
        return;
    }
    let src = Src::new();
    let cache = tempfile::tempdir().unwrap();
    let cold = src.build(cache.path());
    let before = snapshot(cache.path());
    let warm = src.build(cache.path());
    assert_eq!((warm.built, warm.reused), (0, cold.timings.len()));
    assert_eq!(warm.roots, cold.roots);
    assert_eq!(snapshot(cache.path()), before);
}

#[test]
fn stored_strings_have_no_run_ids_and_widths_are_resolved() {
    if !have_slang() {
        return;
    }
    let src = Src::new();
    let cache = tempfile::tempdir().unwrap();
    let s = src.build(cache.path());
    let design = Design::open(&s.index_path).unwrap();
    for t in &s.timings {
        let db = design.module(&t.key).unwrap();
        for p in &db.params {
            let v = db.string(p.value_str);
            assert!(!has_run_id(v), "{}: {v}", t.def_name);
        }
        for i in &db.instances {
            for p in &i.params_override {
                assert!(!has_run_id(db.string(p.value_str)));
            }
        }
        for (_, v) in &t.params {
            assert!(!has_run_id(v), "{v}");
        }
        assert!(!has_run_id(&db.debug_dump().replace(&t.key.to_hex(), "")));
    }
    // ports typed by a `parameter type` get the width of the bound type
    let mut widths: Vec<u32> = specs(&s, "tp_leaf")
        .iter()
        .map(|t| {
            let db = design.module(&t.key).unwrap();
            db.nets[db.ports[0].net.0 as usize].width
        })
        .collect();
    widths.sort();
    // data_t(3), data_t(5), pair_t(8), req_t(9), box_t of pair_t(9), box_t of req_t(10)
    assert_eq!(widths, [3, 5, 8, 9, 9, 10]);
}

#[test]
fn distinct_types_get_distinct_keys_and_equal_types_share_one() {
    if !have_slang() {
        return;
    }
    let src = Src::new();
    let cache = tempfile::tempdir().unwrap();
    let s = src.build(cache.path());
    let leafs = specs(&s, "tp_leaf");
    // pair_t bound directly and passed through tp_mid is one specialization
    assert_eq!(leafs.len(), 6);
    assert_eq!(specs(&s, "tp_mid").len(), 2);
    let values: BTreeSet<&str> = leafs.iter().map(|t| param(t, "T")).collect();
    assert_eq!(values.len(), leafs.len(), "{values:?}");
    let keys: BTreeSet<String> = s.timings.iter().map(|t| t.key.to_hex()).collect();
    assert_eq!(keys.len(), s.timings.len());
    // same typedef name and same text, different definition: only the hash differs
    for name in ["tp_wrap.data_t", "tp_mid.box_t"] {
        let same: Vec<&&str> = values.iter().filter(|v| v.starts_with(name)).collect();
        assert_eq!(same.len(), 2, "{values:?}");
    }
}

#[test]
fn type_definition_edit_changes_key_but_unrelated_counter_shift_does_not() {
    if !have_slang() {
        return;
    }
    let src = Src::new();
    let cache = tempfile::tempdir().unwrap();
    let cold = src.build(cache.path());
    // an unnamed struct elsewhere renumbers slang's `$N` names
    src.write(
        "noise.sv",
        "package tp_noise;\n  typedef struct packed { logic a; } n_t;\nendpackage\n",
    );
    let shifted = src.build(cache.path());
    assert_eq!(shifted.built, 0);
    assert_eq!(shifted.roots, cold.roots);
    // a package typedef behind a type parameter changes the specializations using it
    src.write("pkg.sv", &PKG.replace("[3:0]", "[5:0]"));
    let edited = src.build(cache.path());
    let keys = |s: &BuildStats| -> BTreeSet<String> {
        specs(s, "tp_mid").iter().map(|t| t.key.to_hex()).collect()
    };
    assert!(keys(&cold).is_disjoint(&keys(&edited)));
    assert!(edited.built > 0);
}
