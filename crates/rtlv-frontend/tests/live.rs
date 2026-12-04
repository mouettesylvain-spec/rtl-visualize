//! T15: live build API. Slang-backed tests skip cleanly when slang is absent.
use rtlv_db::*;
use rtlv_frontend::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn have_slang() -> bool {
    match SlangRunner::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("SKIP: slang not available ({e})");
            false
        }
    }
}

const LEAF: &str = "module leaf (input logic a, output logic y);\n  assign y = a;\nendmodule\n";

struct Work {
    dir: tempfile::TempDir,
    cfg: SlangConfig,
}

impl Work {
    /// `leaf.sv` plus `top.sv` with the given text.
    fn new(top: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut w = Work {
            dir,
            cfg: SlangConfig::default(),
        };
        w.write("leaf.sv", LEAF);
        w.write("top.sv", top);
        w.cfg = SlangConfig {
            files: vec![w.path("leaf.sv"), w.path("top.sv")],
            top: Some("top".into()),
            ..Default::default()
        };
        w
    }
    fn path(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }
    fn write(&self, n: &str, t: &str) {
        std::fs::write(self.path(n), t).unwrap();
    }
    fn cache(&self) -> PathBuf {
        self.path("cache")
    }
    fn opts(&self) -> LiveOptions {
        LiveOptions {
            config: self.cfg.clone(),
            cache_root: self.cache(),
            ..Default::default()
        }
    }
    fn builder(&self) -> LiveBuilder {
        LiveBuilder::new(self.opts()).unwrap()
    }
    /// A shell script standing in for slang; `$REAL` is the real one.
    fn fake(&self, body: &str) -> PathBuf {
        let real = SlangRunner::locate().map(|r| r.path).unwrap_or_default();
        let p = self.path("fake-slang");
        std::fs::write(
            &p,
            format!("#!/bin/sh\nREAL='{}'\n{body}\n", real.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }
    /// Entries of the cache that are or were generation directories.
    fn gens(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.cache())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.contains("gen-"))
            .collect();
        v.sort();
        v
    }
}

fn ok(b: &mut LiveBuilder) -> LiveBuild {
    b.build(&CancelToken::new())
        .unwrap_or_else(|f| panic!("{:?}: {f}\n{:#?}", f.kind, f.diagnostics))
}

fn fail(b: &mut LiveBuilder) -> BuildFailure {
    *b.build(&CancelToken::new()).expect_err("should fail")
}

fn module<'a>(b: &'a LiveBuild, def: &str) -> &'a LiveModule {
    b.modules
        .iter()
        .find(|m| m.def_name == def)
        .unwrap_or_else(|| panic!("no module {def}: {:#?}", b.modules))
}

fn db(b: &LiveBuild, def: &str) -> std::sync::Arc<ModuleDb> {
    Design::open(&b.index_path)
        .unwrap()
        .module(&module(b, def).key)
        .unwrap()
}

fn instances(d: &ModuleDb) -> Vec<&str> {
    d.instances.iter().map(|i| d.string(i.name)).collect()
}

fn nets(d: &ModuleDb) -> Vec<&str> {
    d.nets.iter().map(|n| d.string(n.name)).collect()
}

fn flows(d: &ModuleDb) -> Vec<(String, String)> {
    let name = |s: &NetSlice| d.string(d.nets[s.net.idx()].name).to_owned();
    let mut v: Vec<_> = d
        .flow_edges
        .iter()
        .map(|f| (name(&f.src), name(&f.dst)))
        .collect();
    v.sort();
    v
}

fn flow(d: &ModuleDb, a: &str, b: &str) -> bool {
    flows(d).contains(&(a.to_owned(), b.to_owned()))
}

fn says<'a>(d: &'a [Diagnostic], text: &str) -> &'a Diagnostic {
    d.iter()
        .find(|d| d.msg.contains(text))
        .unwrap_or_else(|| panic!("no diagnostic containing `{text}`: {d:#?}"))
}

/// Every file of a directory with its content.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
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

/// A partial build of `top` that has an error located in `top.sv`.
fn partial(top: &str) -> (Work, LiveBuild) {
    let w = Work::new(top);
    let b = ok(&mut w.builder());
    assert_eq!(b.quality, Quality::Partial, "{:#?}", b.diagnostics);
    assert!(!b.skipped && !b.stale);
    assert!(
        b.diagnostics.iter().any(|d| d.severity == Severity::Error
            && d.file.as_deref().is_some_and(|f| f.ends_with(".sv"))
            && d.line > 0
            && d.col > 0),
        "{:#?}",
        b.diagnostics
    );
    // every module of the result opens
    for m in &b.modules {
        db(&b, &m.def_name);
    }
    (w, b)
}

const HEAD: &str = "module top (input logic a, output logic y, output logic z);\n  logic w;\n  leaf u (.a(a), .y(w));\n";

#[test]
fn undeclared_identifier_keeps_the_rest_of_the_expression() {
    if !have_slang() {
        return;
    }
    let (_w, b) = partial(&format!(
        "{HEAD}  assign y = nope & w;\n  assign z = (a + nope2) ^ w;\n  always_comb begin end\nendmodule\n"
    ));
    let d = db(&b, "top");
    assert_eq!(instances(&d), ["u"]);
    for (s, t) in [("w", "y"), ("a", "z"), ("w", "z")] {
        assert!(flow(&d, s, t), "{s}->{t}: {:?}", flows(&d));
    }
    assert_eq!(says(&b.diagnostics, "'nope2'").line, 5);
}

#[test]
fn missing_semicolon_and_unfinished_constructs() {
    if !have_slang() {
        return;
    }
    let corpus = [
        // missing semicolon
        "  logic v\n  assign y = w;\nendmodule\n",
        // unfinished instance
        "  assign y = w;\n  leaf u2 (.a(\nendmodule\n",
        // unfinished assign
        "  assign y = w;\n  assign z = \nendmodule\n",
        // unfinished always
        "  assign y = w;\n  always_comb begin\n    if (a) z = w;\n    else\nendmodule\n",
        // missing endmodule
        "  assign y = w;\n",
        // unterminated comment
        "  assign y = w;\n  /* half\nendmodule\n",
        // garbage in the middle of statements
        "  assign y = w;\n  assign = a;\n  assign q.r = a;\n  always_ff @(posedge a) z <= foo(a);\n  assign z = {a, nope[3:0]} +\nendmodule\n",
    ];
    for tail in corpus {
        let (_w, b) = partial(&format!("{HEAD}{tail}"));
        let d = db(&b, "top");
        assert!(instances(&d).contains(&"u"), "{tail}: {:?}", instances(&d));
        assert!(nets(&d).contains(&"w"), "{tail}");
        db(&b, "leaf");
        if tail.contains("assign y = w") && !tail.starts_with("  logic v") {
            assert!(flow(&d, "w", "y"), "{tail}: {:?}", flows(&d));
        }
    }
}

#[test]
fn dropped_assignments_are_reported() {
    if !have_slang() {
        return;
    }
    let (_w, b) = partial(&format!(
        "{HEAD}  assign y = w;\n  assign z = \nendmodule\n"
    ));
    let d = says(
        &b.diagnostics,
        "continuous assignment in module `top` dropped",
    );
    assert_eq!((d.severity, d.line), (Severity::Warning, 5));
    assert!(d.file.as_deref().unwrap().ends_with("top.sv"));
    let n = b
        .diagnostics
        .iter()
        .filter(|d| d.msg.contains("dropped"))
        .count();
    assert_eq!(n, 1, "{:#?}", b.diagnostics);
}

#[test]
fn duplicate_and_empty_names() {
    if !have_slang() {
        return;
    }
    let (_w, b) = partial(&format!(
        "{HEAD}  logic w;\n  logic [3:0] y;\n  leaf u (.a(a), .y(z));\n  logic ;\n  wire [3:0] ;\n  leaf (.a(a), .y());\n  leaf (.a(a), .y());\n  for (genvar i = 0; i < 2; i++) begin : g\n    leaf (.a(a), .y());\n  end\nendmodule\n"
    ));
    let d = db(&b, "top");
    for names in [nets(&d), instances(&d)] {
        assert!(names.iter().all(|n| !n.is_empty()), "{names:?}");
    }
    let mut n = nets(&d);
    n.sort();
    n.dedup();
    assert_eq!(n.len(), d.nets.len(), "{:?}", nets(&d));
    assert!(instances(&d).contains(&"u$2"), "{:?}", instances(&d));
    assert!(instances(&d).contains(&"$unnamed"), "{:?}", instances(&d));
    says(&b.diagnostics, "duplicate signal `w`");
    says(&b.diagnostics, "duplicate instance `u`");
    says(&b.diagnostics, "instance without a name");
}

#[test]
fn half_typed_headers_and_duplicate_modules() {
    if !have_slang() {
        return;
    }
    for top in [
        "module top (input logic a, output logic y, input lo\n  logic w;\n  leaf u (.a(a), .y(y));\nendmodule\n",
        "module top (input logic a, output logic y, , input logic [ b,\n  output logic );\n  leaf u (.a(a), .y(y));\nendmodule\n",
        "module top (input logic a, output logic y, input logic a);\n  leaf u (.a(a), .y(y));\nendmodule\n",
        "module top (input logic a, output logic y);\n  leaf u (.a(a), .y(y));\nendmodule\nmodule leaf (input logic q);\nendmodule\n",
        "module top (input logic a, output logic y);\n  typedef t t;\n  t s;\n  leaf u (.a(a), .y(y));\nendmodule\n",
    ] {
        let (_w, b) = partial(top);
        assert!(instances(&db(&b, "top")).contains(&"u"), "{top}");
    }
}

#[test]
fn recursion_is_a_diagnostic() {
    if !have_slang() {
        return;
    }
    let (_w, b) = partial(
        "module top (input logic a, output logic y);\n  rr u (.a(a), .y(y));\nendmodule\nmodule rr (input logic a, output logic y);\n  leaf l (.a(a), .y(y));\n  rr again (.a(a), .y());\nendmodule\n",
    );
    let d = says(&b.diagnostics, "recursive instantiation of `rr`");
    assert_eq!(d.line, 6);
    let rr = db(&b, "rr");
    assert_eq!(instances(&rr), ["l", "again"]);
    assert!(matches!(rr.instances[1].child, ChildRef::Unresolved { .. }));
    assert!(matches!(rr.instances[0].child, ChildRef::Resolved { .. }));

    // recursion through parameters: very deep AST, bounded by slang
    let w = Work::new(
        "module top #(parameter N = 0) (input logic a);\n  top #(.N(N+1)) again (.a(a));\nendmodule\n",
    );
    let b = ok(&mut w.builder());
    assert_eq!(b.quality, Quality::Partial);
    assert!(b.modules.len() > 50);
    says(&b.diagnostics, "maximum depth");
}

#[test]
fn long_expressions_do_not_hit_parser_limits() {
    if !have_slang() {
        return;
    }
    let top = |terms: usize| {
        let sum = vec!["a"; terms].join(" ^ ");
        format!("{HEAD}  assign y = {sum};\nendmodule\n")
    };
    let w = Work::new(&top(7900));
    let mut b = w.builder();
    let r = ok(&mut b);
    assert_eq!(r.quality, Quality::Clean, "{:#?}", r.diagnostics);
    assert!(flow(&db(&r, "top"), "a", "y"));
    // beyond what the recursive parser accepts: a failure, not a stack overflow
    w.write("top.sv", &top(40_000));
    let f = fail(&mut b);
    assert_eq!(f.kind, FailureKind::SlangFailed, "{f}");
}

#[test]
fn clean_build_equals_batch_and_reports_implicit_nets() {
    if !have_slang() {
        return;
    }
    let w = Work::new(
        "module top (input logic a, output logic y);\n  leaf u (.a(a), .y(imp));\n  assign y = imp;\nendmodule\n",
    );
    let b = ok(&mut w.builder());
    assert_eq!(b.quality, Quality::Clean, "{:#?}", b.diagnostics);
    let d = says(&b.diagnostics, "implicit net `imp` in module `top`");
    assert_eq!((d.severity, d.line), (Severity::Warning, 2));
    let batch = build_design_incremental(&w.cfg, &w.path("batch"), false).unwrap();
    assert_eq!(b.roots, batch.roots);
    for t in &batch.timings {
        let f = format!("{}.rtlvdb", t.key.to_hex());
        assert_eq!(
            std::fs::read(b.dir.join(&f)).unwrap(),
            std::fs::read(w.path("batch").join(&f)).unwrap(),
            "{}",
            t.def_name
        );
    }
    let top = module(&b, "top");
    assert!(top.changed && !top.orphan && top.line == 1 && top.file.ends_with("top.sv"));
    assert!(b.slang.version.starts_with("slang version"));
    assert!(b.watch.files.contains(&w.path("top.sv")));
    assert!(b.watch.dirs.contains(&w.dir.path().to_path_buf()));
}

#[test]
fn use_before_declaration_is_allowed() {
    if !have_slang() {
        return;
    }
    let w = Work::new(
        "module top (input logic a, output logic y);\n  assign y = later;\n  logic later;\n  leaf u (.a(a), .y(later));\nendmodule\n",
    );
    assert_eq!(ok(&mut w.builder()).quality, Quality::Clean);
    // given by the project already: slang refuses the option twice
    w.write("l.f", "--allow-use-before-declare\n");
    let mut b = w.builder();
    let mut cfg = w.cfg.clone();
    cfg.filelists = vec![w.path("l.f")];
    b.set_config(cfg);
    let r = ok(&mut b);
    assert_eq!(r.quality, Quality::Clean, "{:#?}", r.diagnostics);
}

#[test]
fn generations_are_immutable_linked_and_collected() {
    if !have_slang() {
        return;
    }
    let top = |extra: &str| format!("{HEAD}  assign y = w;\n{extra}endmodule\n");
    let w = Work::new(&top(""));
    let mut b = w.builder();
    let g1 = ok(&mut b);
    assert_eq!(g1.generation, 1);
    assert_eq!(g1.dir, w.cache().join("gen-1"));
    let s1 = snapshot(&g1.dir);
    b.set_displayed(Some(1));

    w.write("top.sv", &top("  assign z = a;\n"));
    let g2 = ok(&mut b);
    assert_eq!(g2.generation, 2);
    assert_eq!(snapshot(&g1.dir), s1, "published generation modified");
    assert!(!module(&g2, "leaf").changed);
    assert!(module(&g2, "top").changed);
    let leaf = format!("{}.rtlvdb", module(&g2, "leaf").key.to_hex());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ino = |d: &Path| std::fs::metadata(d.join(&leaf)).unwrap().ino();
        assert_eq!(ino(&g1.dir), ino(&g2.dir), "unchanged file not linked");
    }

    // the viewer keeps showing 1 while the source breaks twice
    let s2 = snapshot(&g2.dir);
    w.write("top.sv", &top("  assign z = \n"));
    let g3 = ok(&mut b);
    assert_eq!(w.gens(), ["gen-1", "gen-2", "gen-3"]);
    assert_eq!(snapshot(&g2.dir), s2);
    w.write("top.sv", &top("  assign z = w +\n"));
    let g4 = ok(&mut b);
    assert_eq!(w.gens(), ["gen-1", "gen-3", "gen-4"]);
    assert_eq!(snapshot(&g1.dir), s1);
    assert_eq!(g3.quality, Quality::Partial);

    // swap to 4: 1 stays as the previously displayed one
    b.set_displayed(Some(g4.generation));
    w.write("top.sv", &top("  assign z = w;\n"));
    ok(&mut b);
    assert_eq!(w.gens(), ["gen-1", "gen-4", "gen-5"]);

    // numbers are not reused after a restart, even when directories are gone
    drop(b);
    std::fs::remove_dir_all(w.cache().join("gen-5")).unwrap();
    std::fs::create_dir_all(w.cache().join(".tmp-gen-9-dead")).unwrap();
    let mut b = w.builder();
    assert_eq!(ok(&mut b).generation, 6);
    assert!(w.gens().iter().all(|g| !g.starts_with(".tmp")));
}

#[test]
fn one_builder_per_cache() {
    let w = Work::new("module top; endmodule\n");
    let b = w.builder();
    assert!(matches!(
        LiveBuilder::new(w.opts()),
        Err(LiveOpenError::Locked(_))
    ));
    drop(b);
    w.builder();
}

#[test]
fn unchanged_inputs_skip_and_replay_diagnostics() {
    if !have_slang() {
        return;
    }
    let w = Work::new(
        "module top (input logic a, output logic y);\n  leaf u (.a(imp), .y(y));\nendmodule\n",
    );
    let log = w.path("log");
    let fake = w.fake(&format!(
        "echo \"$*\" >> '{}'\nexec \"$REAL\" \"$@\"",
        log.display()
    ));
    let runs = || std::fs::read_to_string(&log).unwrap();
    let count = |version: bool| {
        runs()
            .lines()
            .filter(|l| (*l == "--version") == version)
            .count()
    };
    let mut b = w.builder();
    b.set_slang_path(Some(fake.clone()));
    let first = ok(&mut b);
    assert!(!first.skipped);
    assert!(first.diagnostics.iter().any(|d| d.msg.contains("implicit")));
    assert!(runs().contains("--allow-use-before-declare"));
    b.set_displayed(Some(first.generation));
    let second = ok(&mut b);
    assert!(second.skipped && !second.stale);
    assert_eq!(second.generation, first.generation);
    assert_eq!(second.diagnostics, first.diagnostics);
    assert_eq!(second.roots, first.roots);
    assert_eq!(second.quality, Quality::Clean);
    assert!(second.modules.iter().all(|m| !m.changed));
    assert_eq!(second.watch.files, first.watch.files);
    // also by a new builder
    drop(b);
    let mut b = w.builder();
    b.set_slang_path(Some(fake));
    assert!(ok(&mut b).skipped);
    assert_eq!((count(false), count(true)), (1, 1), "{}", runs());

    // a damaged generation is not reused
    let file = first
        .dir
        .join(format!("{}.rtlvdb", first.modules[0].key.to_hex()));
    std::fs::remove_file(file).unwrap();
    assert!(!ok(&mut b).skipped);
    assert_eq!((count(false), count(true)), (2, 1));

    // partial builds are never skipped; undoing the edit is
    let clean = ok(&mut b);
    assert!(clean.skipped);
    b.set_displayed(Some(clean.generation));
    let good = std::fs::read_to_string(w.path("top.sv")).unwrap();
    w.write("top.sv", &format!("{good}garbage\n"));
    assert!(!ok(&mut b).skipped);
    assert!(!ok(&mut b).skipped);
    w.write("top.sv", &good);
    let back = ok(&mut b);
    assert!(back.skipped && back.quality == Quality::Clean, "{back:#?}");
}

#[test]
fn failures_publish_nothing_and_keep_a_watch_set() {
    if !have_slang() {
        return;
    }
    let mut w = Work::new("`include \"h.svh\"\nmodule top; leaf u(); endmodule\n");
    w.write("h.svh", "// header\n");
    w.cfg.top = Some("nothere".into());
    let mut b = w.builder();
    let f = fail(&mut b);
    assert_eq!(f.kind, FailureKind::NoTop, "{f}");
    says(&f.diagnostics, "not a valid top-level module");
    for n in ["top.sv", "leaf.sv", "h.svh"] {
        assert!(f.watch.files.contains(&w.path(n)), "{n}: {:?}", f.watch);
        assert!(b.watch_set().files.contains(&w.path(n)));
    }
    assert!(w.gens().is_empty());

    // a source that is missing altogether: no JSON
    std::fs::remove_file(w.path("top.sv")).unwrap();
    let f = fail(&mut b);
    assert_eq!(f.kind, FailureKind::SlangFailed, "{f}");
    assert!(f.diagnostics.iter().any(|d| d.severity == Severity::Error));
    assert!(f.watch.files.contains(&w.path("top.sv")));
    assert!(f.slang.is_some());
    assert!(w.gens().is_empty());

    // nothing at all
    let mut empty = Work::new("");
    empty.cfg.files.remove(0);
    empty.cfg.top = None;
    assert_eq!(fail(&mut empty.builder()).kind, FailureKind::NoTop);

    // the broken header of the top: no top left
    let w = Work::new("/* gone\nmodule top; endmodule\n");
    assert_eq!(fail(&mut w.builder()).kind, FailureKind::NoTop);

    let mut b = w.builder();
    b.set_slang_path(Some(w.path("no-such-slang")));
    let f = fail(&mut b);
    assert_eq!(f.kind, FailureKind::SlangUnavailable);
    assert!(f.watch.files.contains(&w.path("top.sv")));
}

#[test]
fn garbage_output_is_a_failure() {
    let w = Work::new("module top; endmodule\n");
    for body in [
        "exit 7",
        "while [ $# -gt 0 ]; do [ \"$1\" = --ast-json ] && printf '{\"design\":' > \"$2\"; shift; done; exit 5",
        "kill -SEGV $$",
    ] {
        let fake = w.fake(&format!("[ \"$1\" = --version ] && exit 0\n{body}"));
        let mut b = w.builder();
        b.set_slang_path(Some(fake));
        assert_eq!(fail(&mut b).kind, FailureKind::SlangFailed, "{body}");
        assert!(w.gens().is_empty());
    }
}

#[cfg(target_os = "linux")]
fn processes_mentioning(text: &str) -> usize {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|e| {
            std::fs::read(e.path().join("cmdline"))
                .is_ok_and(|c| String::from_utf8_lossy(&c).contains(text))
        })
        .count()
}

#[cfg(target_os = "linux")]
#[test]
fn cancel_kills_slang_and_leaves_nothing() {
    let w = Work::new("module top; endmodule\n");
    let started = w.path("started");
    // a marker unique to this run, visible in the grandchild's command line
    let marker = format!("{}", 4000 + std::process::id() % 1000);
    let marker = format!("{marker}.{:06}", std::process::id() % 1_000_000);
    let fake = w.fake(&format!(
        "[ \"$1\" = --version ] && {{ echo fake; exit 0; }}\n: > '{}'\nhead -c 200000 /dev/zero\nsleep {marker} &\nwait",
        started.display()
    ));
    let mut b = w.builder();
    b.set_slang_path(Some(fake));
    for _ in 0..2 {
        let _ = std::fs::remove_file(&started);
        let token = CancelToken::new();
        let t = std::thread::spawn({
            let (token, started, marker) = (token.clone(), started.clone(), marker.clone());
            move || {
                while !started.exists() || processes_mentioning(&marker) == 0 {
                    std::thread::sleep(Duration::from_millis(5));
                }
                token.cancel();
                Instant::now()
            }
        });
        let f = b.build(&token).expect_err("cancelled");
        let took = t.join().unwrap().elapsed();
        assert_eq!(f.kind, FailureKind::Cancelled);
        assert!(took < Duration::from_millis(200), "{took:?}");
        assert!(f.watch.files.contains(&w.path("top.sv")));
        assert!(w.gens().is_empty(), "{:?}", w.gens());
        let t = Instant::now();
        while processes_mentioning(&marker) > 0 && t.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(processes_mentioning(&marker), 0, "process left behind");
        assert_eq!(
            processes_mentioning(w.path("fake-slang").to_str().unwrap()),
            0
        );
    }
    // cancelled before it starts
    let token = CancelToken::new();
    token.cancel();
    assert_eq!(b.build(&token).unwrap_err().kind, FailureKind::Cancelled);
}

/// Cancel at various moments of a real build, including parsing and module building.
#[test]
fn cancel_is_prompt_at_any_stage() {
    if !have_slang() {
        return;
    }
    let mut body = String::new();
    for i in 0..3000 {
        body += &format!("  logic [31:0] s{i};\n  assign s{i} = {{32{{a}}}} ^ 32'd{i};\n");
    }
    let w = Work::new(&format!(
        "module top (input logic a, output logic y);\n{body}  leaf u (.a(a), .y(y));\nendmodule\n"
    ));
    let mut b = w.builder();
    let mut cancelled = 0;
    let mut worst = Duration::ZERO;
    for step in 0..60 {
        let token = CancelToken::new();
        let delay = Duration::from_millis(5 + step * step * 4);
        let t = std::thread::spawn({
            let token = token.clone();
            move || {
                std::thread::sleep(delay);
                let at = Instant::now();
                token.cancel();
                at
            }
        });
        let r = b.build(&token);
        let returned = Instant::now();
        let at = t.join().unwrap();
        match r {
            Err(f) => {
                assert_eq!(f.kind, FailureKind::Cancelled, "{f}");
                worst = worst.max(returned.saturating_duration_since(at));
                cancelled += 1;
                assert!(w.gens().is_empty(), "{:?}", w.gens());
            }
            Ok(_) => break,
        }
    }
    eprintln!("{cancelled} cancelled builds, slowest return {worst:?}");
    assert!(cancelled > 0);
    assert!(worst < Duration::from_millis(200), "{worst:?}");
}

#[test]
fn inputs_changing_during_the_run_make_the_result_stale() {
    if !have_slang() {
        return;
    }
    // before slang reads, after it has read, and a header it only learns about later
    for (when, file) in [
        ("before", "top.sv"),
        ("after", "top.sv"),
        ("after", "inc/h.svh"),
    ] {
        let mut w = Work::new("`include \"h.svh\"\nmodule top; endmodule\n");
        std::fs::create_dir(w.path("inc")).unwrap();
        w.write("inc/h.svh", "// one\n");
        w.cfg.incdirs = vec![w.path("inc")];
        let edit = format!("echo '// edit' >> '{}'", w.path(file).display());
        let once = w.path("once");
        let (pre, post) = if when == "before" {
            (edit.as_str(), ":")
        } else {
            (":", edit.as_str())
        };
        let fake = w.fake(&format!(
            "[ \"$1\" = --version ] && exec \"$REAL\" --version\nif [ -e '{o}' ]; then exec \"$REAL\" \"$@\"; fi\n: > '{o}'\n{pre}\n\"$REAL\" \"$@\"; r=$?\n{post}\nexit $r",
            o = once.display()
        ));
        let mut b = w.builder();
        b.set_slang_path(Some(fake));
        let first = ok(&mut b);
        assert!(first.stale, "{when} {file}: {:#?}", first.diagnostics);
        says(&first.diagnostics, "changed while");
        let second = ok(&mut b);
        assert!(!second.skipped && !second.stale, "{when} {file}");
    }
}

const ORPHANS: &str = "module orphan #(parameter int W = 3) (input logic [W-1:0] d, output logic [W-1:0] q);\n  sub s (.a(d[0]), .y(q[0]));\nendmodule\nmodule sub (input logic a, output logic y);\n  assign y = a;\nendmodule\nmodule needsp #(parameter int W) (input logic [W-1:0] d);\nendmodule\ninterface ifc; logic s; endinterface\nmodule needsif (ifc b);\nendmodule\n";

#[test]
fn orphan_modules_are_viewable_through_extra_tops() {
    if !have_slang() {
        return;
    }
    let w = Work::new(
        "module top (input logic a, output logic y);\n  leaf u (.a(a), .y(y));\nendmodule\n",
    );
    w.write("lib.sv", ORPHANS);
    let mut b = w.builder();
    let plain = ok(&mut b);
    assert_eq!(plain.modules.len(), 2);
    let plain_files = snapshot(&plain.dir);
    b.set_displayed(Some(plain.generation));

    b.set_extra_files(vec![w.path("lib.sv"), w.path("leaf.sv"), w.path("gone.sv")]);
    b.set_extra_tops(vec!["orphan".into(), "leaf".into(), "top".into()]);
    let r = ok(&mut b);
    assert!(!r.skipped);
    assert_eq!(r.quality, Quality::Clean, "{:#?}", r.diagnostics);
    assert_eq!(r.roots[0].0, "top");
    let names: Vec<_> = r.roots.iter().map(|r| r.0.as_str()).collect();
    assert!(names.contains(&"orphan") && names.contains(&"leaf"));
    for (def, orphan) in [
        ("top", false),
        ("leaf", false),
        ("orphan", true),
        ("sub", true),
    ] {
        assert_eq!(module(&r, def).orphan, orphan, "{def}");
    }
    assert!(r.dropped_tops.is_empty());
    assert!(!module(&r, "top").changed && !module(&r, "leaf").changed);
    assert!(module(&r, "orphan").changed);
    for (f, bytes) in plain_files.iter().filter(|f| f.0.ends_with("rtlvdb")) {
        assert_eq!(&std::fs::read(r.dir.join(f)).unwrap(), bytes);
    }
    says(&r.diagnostics, "does not exist");
    assert!(r.watch.files.contains(&w.path("lib.sv")));
    assert!(r.watch.files.contains(&w.path("gone.sv")));
}

#[test]
fn extra_tops_that_cannot_elaborate_are_dropped() {
    if !have_slang() {
        return;
    }
    let mut w = Work::new(
        "module top (input logic a, output logic y);\n  leaf u (.a(a), .y(y));\nendmodule\n",
    );
    w.write("lib.sv", ORPHANS);
    w.cfg.files.push(w.path("lib.sv"));
    let mut opts = w.opts();
    opts.extra_tops = ["orphan", "needsp", "needsif", "nothere", "ifc"]
        .map(String::from)
        .to_vec();
    let mut b = LiveBuilder::new(opts).unwrap();
    let r = ok(&mut b);
    assert_eq!(r.quality, Quality::Clean, "{:#?}", r.diagnostics);
    let mut dropped = r.dropped_tops.clone();
    dropped.sort();
    assert_eq!(dropped, ["ifc", "needsif", "needsp", "nothere"]);
    for t in &dropped {
        says(&r.diagnostics, &format!("additional top `{t}`"));
    }
    assert!(r.diagnostics.iter().all(|d| d.severity != Severity::Error));
    assert!(module(&r, "orphan").orphan);
    let again = ok(&mut b);
    assert!(again.skipped, "{:#?}", again.diagnostics);
    assert_eq!(again.dropped_tops, r.dropped_tops);
    assert_eq!(again.diagnostics, r.diagnostics);
    // a different request is not answered from the cache
    b.set_extra_tops(vec!["orphan".into()]);
    let fewer = ok(&mut b);
    assert!(!fewer.skipped && fewer.dropped_tops.is_empty());

    // without a configured top everything is a top already
    w.cfg.top = None;
    b.set_config(w.cfg.clone());
    b.set_extra_tops(vec!["sub".into(), "nothere".into()]);
    let auto = ok(&mut b);
    assert!(auto.modules.iter().all(|m| !m.orphan));
    module(&auto, "top");
    module(&auto, "orphan");
    assert_eq!(auto.dropped_tops, ["nothere"]);
}

#[test]
fn module_names_of_a_file() {
    let w = Work::new("// module no\nmodule top; endmodule\nmodule other; endmodule\n");
    assert_eq!(
        module_names_in_file(w.path("top.sv")).unwrap(),
        ["top", "other"]
    );
}
