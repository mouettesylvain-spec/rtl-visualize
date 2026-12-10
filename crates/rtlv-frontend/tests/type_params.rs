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
/// different memory layout would; reverses their relative order too. Structural (T53,
/// T52 proposal item 6): `addr` field values and symbol references in strings, whatever
/// their digit count (glibc malloc / non-PIE builds give 8-9 digits). The JSON text is
/// rewritten in place, so key order is kept.
fn relocate(json: &str) -> String {
    let moved = |v: &str| (999_999_999_999_999u64 - v.parse::<u64>().unwrap()).to_string();
    let b = json.as_bytes();
    let mut out = String::with_capacity(json.len());
    let mut last_key = String::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let mut j = i + 1;
                while b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let content = &json[i + 1..j];
                let mut k = j + 1;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                let is_key = k < b.len() && b[k] == b':';
                out.push('"');
                if is_key || last_key == "literal" {
                    out += content;
                } else {
                    out += &map_refs(content, moved);
                }
                out.push('"');
                if is_key {
                    content.clone_into(&mut last_key);
                }
                i = j + 1;
            }
            c if c.is_ascii_digit() => {
                let mut j = i;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if last_key == "addr" {
                    out += &moved(&json[i..j]);
                } else {
                    out += &json[i..j];
                }
                i = j;
            }
            _ => {
                let c = json[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// Ranges of the symbol references (`<n> name`, `<n> ` at the end) in a string: a digit
/// run at the start or after `( , < { [ ;` or a space, followed by a space and an
/// identifier or the end.
fn ref_numbers(s: &str) -> Vec<(usize, usize)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b[i].is_ascii_digit()
            && (i == 0 || matches!(b[i - 1], b'(' | b',' | b'<' | b'{' | b'[' | b';' | b' '));
        if !starts {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        let after = b.get(j + 1).copied();
        if b.get(j) == Some(&b' ')
            && after.is_none_or(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'$' | b'\\'))
        {
            out.push((i, j));
        }
        i = j;
    }
    out
}

fn map_refs(s: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for (a, z) in ref_numbers(s) {
        out += &s[last..a];
        out += &f(&s[a..z]);
        last = z;
    }
    out += &s[last..];
    out
}

#[test]
fn relocation_is_structural() {
    let j = r#"{"addr":12345678,"type":"t#(23456789 x,7 y)","literal":"12 apples","s":"9 ","v":"8'h1 2"}"#;
    let m = relocate(j);
    assert_eq!(
        m,
        r#"{"addr":999999987654321,"type":"t#(999999976543210 x,999999999999992 y)","literal":"12 apples","s":"999999999999990 ","v":"8'h1 2"}"#
    );
    assert!(has_run_id("pair#(12345678 x)") && !has_run_id("logic[3:0]"));
    assert!(has_run_id("struct packed{1234 a b;1234 a c;}"));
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

/// Has a `<number> name` symbol reference (any length) or a `$<n>` counter.
fn has_run_id(s: &str) -> bool {
    let addr = !ref_numbers(s).is_empty();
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
        // every stored string (the debug dump has `net 0 clk`-like text of its own)
        for x in &db.strings {
            assert!(!has_run_id(x), "{}: {x}", t.def_name);
        }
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
