//! T29: a slang child cannot exhaust the machine. Every slang that is given a runaway
//! design here runs under `ulimit -v`, so a broken guard fails the test, not the host.
#![cfg(target_os = "linux")]

use rtlv_frontend::*;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const CAP_KB: u64 = 3_000_000;
const LEAF: &str = "module leaf (input logic a, output logic y);\n  assign y = a;\nendmodule\n";
/// Instantiates its parent, which instantiates `leaf` twice.
const BRANCHING: &str =
    "module leaf (input logic a, output logic y);\n  mid u_r (.a(a), .y(y));\nendmodule\n";
/// The same with a new parameter value at every level: slang reports the depth instead.
const PARAMETRIC: &str = "module leaf #(parameter int N = 0) (input logic a, output logic y);\n  leaf #(N + 1) u_r (.a(a), .y(y));\n  leaf #(N + 2) u_s (.a(a), .y());\nendmodule\n";
const DESIGN: &str = "module mid (input logic a, output logic y);\n  logic t;\n  leaf l0 (.a(a), .y(t));\n  leaf l1 (.a(t), .y(y));\nendmodule\nmodule top (input logic a, output logic y);\n  mid u_mid (.a(a), .y(y));\nendmodule\n";

/// Stock slang and, when built, the helper.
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
        eprintln!("helper not built: stock only");
    }
    v
}

struct Work(tempfile::TempDir);

impl Work {
    fn new() -> Work {
        let w = Work(tempfile::tempdir().unwrap());
        w.write("leaf.sv", LEAF);
        w.write("top.sv", DESIGN);
        w
    }
    fn path(&self, n: &str) -> PathBuf {
        self.0.path().join(n)
    }
    fn write(&self, n: &str, t: &str) {
        std::fs::write(self.path(n), t).unwrap();
    }
    fn config(&self) -> SlangConfig {
        SlangConfig {
            files: vec![self.path("leaf.sv"), self.path("top.sv")],
            top: Some("top".into()),
            ..Default::default()
        }
    }
    /// `real` under an address-space cap.
    fn capped(&self, real: &Path) -> PathBuf {
        let p = self.path("capped-slang");
        let real = real.display();
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then exec '{real}' --version; fi\nulimit -v {CAP_KB}\nexec '{real}' \"$@\"\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
}

/// Peak resident size, sampled from outside, of processes whose command line names `dir`.
fn sampled_peak<T>(dir: &Path, run: impl FnOnce() -> T) -> (T, u64) {
    let (stop, peak) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicU64::new(0)),
    );
    let sampler = std::thread::spawn({
        let (stop, peak, dir) = (stop.clone(), peak.clone(), dir.display().to_string());
        move || {
            while !stop.load(Ordering::SeqCst) {
                for e in std::fs::read_dir("/proc").unwrap().flatten() {
                    let ours = std::fs::read(e.path().join("cmdline"))
                        .is_ok_and(|c| String::from_utf8_lossy(&c).contains(&dir));
                    if !ours {
                        continue;
                    }
                    let status = std::fs::read_to_string(e.path().join("status"));
                    let kb = status.ok().and_then(|s| {
                        let l = s.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
                        l.split_whitespace().next()?.parse::<u64>().ok()
                    });
                    peak.fetch_max(kb.unwrap_or(0), Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    });
    let r = run();
    stop.store(true, Ordering::SeqCst);
    sampler.join().unwrap();
    (r, peak.load(Ordering::SeqCst) / 1024)
}

fn names_the_recursion(d: &Diagnostic, said: &str) {
    assert_eq!(d.severity, Severity::Error);
    assert!(
        d.msg.contains("slang was stopped")
            && d.msg.contains("likely a recursive instantiation")
            && d.msg.contains(said),
        "{d}"
    );
    assert!(
        d.file.as_deref().is_some_and(|f| f.ends_with("leaf.sv")) && d.line > 0 && d.col > 0,
        "{d}"
    );
}

const CASES: [(&str, &str); 2] = [
    (BRANCHING, "infinitely recursive instantiation of 'u_r'"),
    (PARAMETRIC, "exceeded maximum depth"),
];

#[test]
fn a_runaway_live_build_is_stopped_and_the_next_save_recovers() {
    for slang in binaries() {
        let w = Work::new();
        let mut b = LiveBuilder::new(LiveOptions {
            config: w.config(),
            cache_root: w.path("cache"),
            ..Default::default()
        })
        .unwrap();
        b.set_slang_path(Some(w.capped(&slang)));
        let good = b.build(&CancelToken::new()).expect("good");
        let index = std::fs::read(&good.index_path).unwrap();
        for (leaf, said) in CASES {
            w.write("leaf.sv", leaf);
            let t = Instant::now();
            let (r, peak) = sampled_peak(w.0.path(), || b.build(&CancelToken::new()));
            let took = t.elapsed();
            let f = r.expect_err("runaway");
            eprintln!("{}: {took:?}, peak {peak} MB: {f}", slang.display());
            assert_eq!(f.kind, FailureKind::SlangFailed);
            assert!(f.message.contains("memory limit"), "{}", f.message);
            names_the_recursion(&f.diagnostics[0], said);
            assert!(peak > 0 && peak < 600, "peak {peak} MB");
            assert!(took < Duration::from_secs(30), "{took:?}");
            assert!(f.watch.files.contains(&w.path("leaf.sv")));
            assert_eq!(std::fs::read(&good.index_path).unwrap(), index);
            w.write("leaf.sv", LEAF);
            let again = b.build(&CancelToken::new()).expect("fixed");
            assert_eq!(again.quality, Quality::Clean);
        }
    }
}

#[test]
fn a_runaway_batch_run_is_stopped() {
    for slang in binaries() {
        for (leaf, said) in CASES {
            let w = Work::new();
            w.write("leaf.sv", leaf);
            let runner = SlangRunner::at(w.capped(&slang)).unwrap();
            let (r, peak) = sampled_peak(w.0.path(), || runner.run_ast_json(&w.config()));
            let e = r.expect_err("runaway");
            eprintln!("{}: peak {peak} MB: {e}", slang.display());
            let FrontendError::Slang { diagnostics } = &e else {
                panic!("{e}");
            };
            names_the_recursion(&diagnostics[0], said);
            assert!(peak > 0 && peak < 600, "peak {peak} MB");
            assert!(e.to_string().contains("slang was stopped"), "{e}");
        }
    }
}
