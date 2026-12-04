//! T29: bytes that are not UTF-8 (sources in Latin-1 and the like) never make the
//! frontend fail, and the databases do not depend on which slang produced them.

use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn binaries() -> Vec<PathBuf> {
    let Ok(stock) = SlangRunner::locate() else {
        eprintln!("SKIP: slang not available");
        return Vec::new();
    };
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rtlv-slang/rtlv-slang");
    let mut v = vec![stock.path];
    if helper.is_file() {
        v.push(helper);
    } else {
        assert!(
            std::env::var_os("RTLV_REQUIRE_HELPER").is_none(),
            "helper not built"
        );
        eprintln!("helper not built: stock only");
    }
    v
}

/// Bad bytes in comments, a macro, strings, an attribute, a constant connection and
/// string parameters that differ in nothing else.
const SOURCE: &[u8] = b"// caf\xe9
`define MSG \"gr\xfcn text\"
module leaf #(parameter string S = \"\") (input logic [7:0] a, output logic y);
  initial $display(S);
  assign y = ^a;
endmodule
module top (input logic a, output logic y, output logic z);
  /* bl\xf6ck comment */
  localparam string K = \"k\xe9y value\";
  initial $display(\"d\xe9bit\", `MSG, K);
  (* note = \"\xb0C max\" *) logic w;
  leaf #(.S(\"\xe9tude un\")) u1 (.a(\"\xb0\"), .y(w));
  leaf #(.S(\"\xeatude un\")) u2 (.a(8'(a)), .y(z));
  assign y = w;
endmodule
";

struct Work(tempfile::TempDir);

impl Work {
    fn new(source: &[u8]) -> Work {
        let w = Work(tempfile::tempdir().unwrap());
        std::fs::write(w.path("top.sv"), source).unwrap();
        w
    }
    fn path(&self, n: &str) -> PathBuf {
        self.0.path().join(n)
    }
    fn config(&self) -> SlangConfig {
        SlangConfig {
            files: vec![self.path("top.sv")],
            top: Some("top".into()),
            ..Default::default()
        }
    }
    fn live(&self, config: SlangConfig, slang: &Path, cache: &str) -> LiveBuilder {
        let mut b = LiveBuilder::new(LiveOptions {
            config,
            cache_root: self.path(cache),
            ..Default::default()
        })
        .unwrap();
        b.set_slang_path(Some(slang.to_owned()));
        b
    }
}

fn databases(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| {
            let n = e.file_name().into_string().unwrap();
            n == "index.json" || n.ends_with(".rtlvdb")
        })
        .map(|e| {
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn check(index: &Path) {
    let d = Design::open(index).unwrap();
    let top = d.module(&d.roots()[0].1).unwrap();
    let names: Vec<_> = top.instances.iter().map(|i| top.string(i.name)).collect();
    assert_eq!(names, ["u1", "u2"]);
    // strings that differ only in the bad byte stay different, read as Latin-1
    let mut values = Vec::new();
    for i in &top.instances {
        let ChildRef::Resolved { key, .. } = i.child else {
            panic!("unresolved");
        };
        let leaf = d.module(&key).unwrap();
        values.push((key, leaf.string(leaf.params[0].value_str).to_owned()));
    }
    assert_ne!(values[0].0, values[1].0);
    assert!(values[0].1.contains("étude un"), "{values:?}");
    assert!(values[1].1.contains("êtude un"), "{values:?}");
}

#[test]
fn batch_and_live_build_latin1_sources_identically() {
    let mut batch = Vec::new();
    let mut live = Vec::new();
    let w = Work::new(SOURCE);
    for (n, slang) in binaries().iter().enumerate() {
        let runner = SlangRunner::at(slang.clone()).unwrap();
        let ast = runner.run_ast_json(&w.config()).expect("batch");
        let built = build_design_from_ast(&ast, &w.path(&format!("batch{n}"))).expect("build");
        check(&built.index_path);
        batch.push(databases(built.index_path.parent().unwrap()));
        let b = w
            .live(w.config(), slang, &format!("live{n}"))
            .build(&CancelToken::new())
            .expect("live");
        assert_eq!(b.quality, Quality::Clean, "{:#?}", b.diagnostics);
        check(&b.index_path);
        live.push(databases(&b.dir));
    }
    for runs in [batch, live] {
        for other in runs.iter().skip(1) {
            assert_eq!(&runs[0], other, "helper and stock differ");
        }
    }
}

/// A filelist may carry the same bytes in a comment; the next build is still skipped.
#[test]
fn a_latin1_comment_in_a_filelist() {
    let w = Work::new(SOURCE);
    let list = w.path("files.f");
    let mut text = b"// liste des fichiers \xe9\n".to_vec();
    text.extend(format!("{}\n", w.path("top.sv").display()).into_bytes());
    std::fs::write(&list, text).unwrap();
    let config = SlangConfig {
        filelists: vec![list],
        top: Some("top".into()),
        ..Default::default()
    };
    for slang in binaries() {
        let mut b = w.live(config.clone(), &slang, "cache-f");
        b.build(&CancelToken::new()).expect("first");
        let again = b.build(&CancelToken::new()).expect("second");
        assert!(again.skipped);
    }
}

/// slang takes a Latin-1 letter for the first byte of a longer sequence, so one right
/// before a closing quote swallows it, and non-ASCII identifiers are errors. Both are
/// slang's own diagnostics; a live build still publishes what is left.
#[test]
fn what_slang_itself_rejects_is_a_partial_build() {
    let sources: [&[u8]; 2] = [
        b"module top (input logic a, output logic y);\n  initial $display(\"caf\xe9\");\n  assign y = a;\nendmodule\n",
        b"module top (input logic a, output logic y);\n  logic na\xefve;\n  assign y = a;\nendmodule\n",
    ];
    for source in sources {
        let w = Work::new(source);
        for (n, slang) in binaries().iter().enumerate() {
            let runner = SlangRunner::at(slang.clone()).unwrap();
            let e = runner.run_ast_json(&w.config()).expect_err("slang rejects");
            assert!(matches!(e, FrontendError::Slang { .. }), "{e}");
            let b = w
                .live(w.config(), slang, &format!("live{n}"))
                .build(&CancelToken::new())
                .expect("live");
            assert_eq!(b.quality, Quality::Partial);
        }
    }
}
