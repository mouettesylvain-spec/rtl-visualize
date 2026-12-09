//! T17b: helper discovery and fallback end to end, in batch and live builds, with shell
//! scripts standing in for the helper and for stock slang (which they forward to).
//! A single test in its own process, because it changes the environment.
//! Slang-backed; skips if absent.
#![cfg(unix)]
use rtlv_frontend::*;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Work {
    dir: tempfile::TempDir,
    real: SlangRunner,
}

impl Work {
    fn path(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }
    fn write(&self, n: &str, t: &str) {
        std::fs::write(self.path(n), t).unwrap();
    }
    fn script(&self, n: &str, body: &str) -> PathBuf {
        let p = self.path(n);
        self.write(
            n,
            &format!(
                "#!/bin/sh\nREAL='{}'\nLOG='{}'\n{body}\n",
                self.real.path.display(),
                self.path(&format!("{n}.log")).display()
            ),
        );
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    /// A helper that answers `--version` properly and otherwise does `run`.
    fn helper(&self, n: &str, run: &str) -> PathBuf {
        self.script(
            n,
            &format!(
                "if [ \"$1\" = --version ]; then echo '{}'; echo 'rtlv protocol 2'; exit 0; fi\n\
                 echo run >> \"$LOG\"\n{run}",
                self.real.version
            ),
        )
    }
    /// How often `script` ran slang (not counting `--version`).
    fn runs(&self, script: &str) -> usize {
        std::fs::read_to_string(self.path(&format!("{script}.log")))
            .map_or(0, |s| s.lines().count())
    }
    fn cfg(&self) -> SlangConfig {
        SlangConfig {
            files: vec![self.path("top.sv")],
            top: Some("top".into()),
            ..Default::default()
        }
    }
    fn live(&self, cache: &str) -> LiveBuilder {
        LiveBuilder::new(LiveOptions {
            config: self.cfg(),
            cache_root: self.path(cache),
            ..Default::default()
        })
        .unwrap()
    }
    fn batch(&self, cache: &str) -> (BuildStats, SlangUse) {
        build_design_incremental_reported(&self.cfg(), &self.path(cache), false)
            .unwrap_or_else(|e| panic!("{cache}: {e}"))
    }
}

/// Redirect the JSON output: `$j` is the file named after `--ast-json`.
const FIND_JSON: &str = "j=; p=; for a in \"$@\"; do [ \"$p\" = --ast-json ] && j=$a; p=$a; done\n";

fn set(k: &str, v: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: this is the only test of this binary; builds are not running meanwhile.
    unsafe { std::env::set_var(k, v) };
}

fn ok(b: &mut LiveBuilder) -> LiveBuild {
    b.build(&CancelToken::new())
        .unwrap_or_else(|f| panic!("{:?}: {f}\n{:#?}", f.kind, f.diagnostics))
}

fn index_version(index: &Path) -> String {
    rtlv_db::DesignIndex::read(index).unwrap().slang_version
}

fn ran(u: SlangUse) -> String {
    match u {
        SlangUse::Ran {
            reason,
            not_cached: None,
        } => reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn discovery_and_fallback() {
    set("RTLV_SLANG_HELPER", "off");
    let Ok(real) = SlangRunner::locate() else {
        eprintln!("SKIP: slang not available");
        return;
    };
    let w = Work {
        dir: tempfile::tempdir().unwrap(),
        real,
    };
    w.write(
        "top.sv",
        "module top (input logic a, output logic y);\n  assign y = a;\nendmodule\n",
    );
    let version = w.real.version.clone();
    assert!(!version.contains('\n'));
    let stock = w.script(
        "stock",
        "[ \"$1\" = --version ] || echo run >> \"$LOG\"\nexec \"$REAL\" \"$@\"",
    );
    set("RTLV_SLANG", &stock);
    std::thread::sleep(Duration::from_millis(100));

    // a working helper is used, and is what the manifests are keyed by
    let good = w.helper("good", "exec \"$REAL\" \"$@\"");
    set("RTLV_SLANG_HELPER", &good);
    let mut b = w.live("live-good");
    let r = ok(&mut b);
    assert_eq!((&r.slang.path, &r.slang.notice), (&good, &None));
    assert_eq!(r.slang.version, version, "first --version line only");
    assert_eq!(index_version(&r.index_path), version);
    assert!(ok(&mut b).skipped);
    let (s, u) = w.batch("batch-good");
    ran(u);
    assert_eq!(s.slang.as_ref().unwrap().path, good);
    assert_eq!(index_version(&s.index_path), version);
    let (s, u) = w.batch("batch-good");
    assert_eq!(u, SlangUse::Skipped);
    assert_eq!(s.slang.unwrap().path, good);
    assert_eq!((w.runs("good"), w.runs("stock")), (2, 0));
    let d = build_design(&w.cfg(), &w.path("plain")).unwrap();
    assert_eq!(d.slang.unwrap().path, good);

    // a replaced helper is a changed input
    w.helper("good", "exec \"$REAL\" \"$@\" # rebuilt");
    assert!(!ok(&mut b).skipped);
    let reason = ran(w.batch("batch-good").1);
    assert!(reason.contains("slang binary"), "{reason}");

    // switching the helper off is one too
    set("RTLV_SLANG_HELPER", "off");
    let r = ok(&mut b);
    assert!(!r.skipped);
    assert_eq!((&r.slang.path, &r.slang.notice), (&stock, &None));

    // every way of failing falls back to stock, with a notice that survives skips
    let json = |write: &str, code: u8| format!("{FIND_JSON}{write} > \"$j\"\nexit {code}");
    let broken = [
        ("segv", "kill -SEGV $$".to_owned()),
        (
            "ice",
            "echo 'internal compiler error: x'; exit 4".to_owned(),
        ),
        ("loader", "exit 127".to_owned()),
        ("silent", "exit 0".to_owned()),
        ("garbage", json("echo nonsense", 0)),
        ("truncated", json("printf '{\"design\":{'", 0)),
        (
            "option",
            "echo \"error: unknown command line argument '--x'\" >&2; exit 1".to_owned(),
        ),
    ];
    for (name, run) in &broken {
        let h = w.helper(name, run);
        set("RTLV_SLANG_HELPER", &h);
        let before = w.runs("stock");
        let mut b = w.live(&format!("live-{name}"));
        let r = ok(&mut b);
        assert_eq!(r.quality, Quality::Clean, "{name}");
        assert_eq!(r.slang.path, stock, "{name}");
        let n = r.slang.notice.clone().expect("notice");
        assert!(
            n.contains("failed") && n.contains("used stock slang"),
            "{n}"
        );
        assert_eq!((w.runs(name), w.runs("stock")), (1, before + 1), "{name}");
        let again = ok(&mut b);
        assert!(again.skipped, "{name}");
        assert_eq!(again.slang, r.slang);

        let (s, u) = w.batch(&format!("batch-{name}"));
        ran(u);
        let info = s.slang.unwrap();
        assert_eq!(info.path, stock, "{name}");
        assert!(info.notice.is_some());
        let (s, u) = w.batch(&format!("batch-{name}"));
        assert_eq!(u, SlangUse::Skipped, "{name}");
        assert_eq!(s.slang.unwrap(), info);
        assert_eq!((w.runs(name), w.runs("stock")), (2, before + 2), "{name}");
    }

    // a live build also needs the output of a run that found errors
    let h = w.helper("cut", &json("printf '{\"design\":{'", 5));
    set("RTLV_SLANG_HELPER", &h);
    let r = ok(&mut w.live("live-cut"));
    assert_eq!((r.quality, &r.slang.path), (Quality::Clean, &stock));
    assert!(r.slang.notice.unwrap().contains("unusable output"));

    // after a fallback the stand-in is an input as well
    set("RTLV_SLANG_HELPER", w.path("segv"));
    w.script(
        "stock",
        "[ \"$1\" = --version ] || echo run >> \"$LOG\"\nexec \"$REAL\" \"$@\" # upgraded",
    );
    assert!(!ok(&mut w.live("live-segv")).skipped);
    let reason = ran(w.batch("batch-segv").1);
    assert!(reason.contains("fallback slang"), "{reason}");

    // incompatible helpers never run
    let old = w.script(
        "old",
        "if [ \"$1\" = --version ]; then echo 'slang version 1.0'; echo 'rtlv protocol 2'; exit 0; fi\n\
         echo run >> \"$LOG\"",
    );
    set("RTLV_SLANG_HELPER", &old);
    let mut b = w.live("live-old");
    for skipped in [false, true] {
        let r = ok(&mut b);
        assert_eq!((r.skipped, &r.slang.path), (skipped, &stock));
        assert!(r.slang.notice.unwrap().contains("version mismatch"));
    }
    let info = w.batch("batch-old").0.slang.unwrap();
    assert!(info.notice.unwrap().contains("version mismatch"));
    assert_eq!(w.runs("old"), 0);
    // the notice goes away with its cause
    set("RTLV_SLANG_HELPER", "off");
    let r = ok(&mut b);
    assert!(r.skipped && r.slang.notice.is_none());

    // errors in the sources are the answer, not a failure of the helper
    let good = w.helper("good2", "exec \"$REAL\" \"$@\"");
    set("RTLV_SLANG_HELPER", &good);
    w.write(
        "top.sv",
        "module top (input logic a, output logic y);\n  assign y = nope;\nendmodule\n",
    );
    let before = w.runs("stock");
    let r = ok(&mut w.live("live-errors"));
    assert_eq!(r.quality, Quality::Partial);
    assert_eq!((&r.slang.path, &r.slang.notice), (&good, &None));
    let e = build_design(&w.cfg(), &w.path("errors")).unwrap_err();
    assert!(matches!(e, FrontendError::Slang { .. }), "{e}");
    assert_eq!(w.runs("stock"), before);

    // when stock fails too, the failure still carries the notice
    set("RTLV_SLANG_HELPER", w.path("segv"));
    let e = build_design(&w.cfg(), &w.path("errors")).unwrap_err();
    let FrontendError::Slang { diagnostics } = e else {
        panic!("{e}");
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.msg.contains("used stock slang")),
        "{diagnostics:#?}"
    );
    w.write("top.sv", "module other; endmodule\n");
    let f = w
        .live("live-notop")
        .build(&CancelToken::new())
        .expect_err("no top");
    let info = f.slang.expect("slang");
    assert_eq!(info.path, stock);
    assert!(info.notice.is_some());

    // cancelling is not a failure of the helper: stock is not started
    let slow = w.helper("slow", "sleep 30");
    set("RTLV_SLANG_HELPER", &slow);
    let before = w.runs("stock");
    let token = CancelToken::new();
    let t = {
        let token = token.clone();
        let log = w.path("slow.log");
        std::thread::spawn(move || {
            let t = Instant::now();
            while !log.exists() && t.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(5));
            }
            token.cancel();
        })
    };
    let f = w.live("live-slow").build(&token).expect_err("cancelled");
    t.join().unwrap();
    assert_eq!(f.kind, FailureKind::Cancelled);
    assert_eq!(f.slang.unwrap().notice, None);
    assert_eq!((w.runs("slow"), w.runs("stock")), (1, before));

    // a bad path is an error
    set("RTLV_SLANG_HELPER", w.path("nope"));
    let f = w
        .live("live-bad")
        .build(&CancelToken::new())
        .expect_err("bad path");
    assert_eq!(f.kind, FailureKind::SlangUnavailable);
    assert!(f.message.contains("RTLV_SLANG_HELPER"), "{}", f.message);
    let e = build_design(&w.cfg(), &w.path("bad")).unwrap_err();
    assert!(e.to_string().contains("RTLV_SLANG_HELPER"), "{e}");

    // an explicitly set slang binary is used as it is
    set("RTLV_SLANG_HELPER", w.path("segv"));
    w.write("top.sv", "module top; endmodule\n");
    let mut b = w.live("live-explicit");
    b.set_slang_path(Some(w.real.path.clone()));
    let r = ok(&mut b);
    assert_eq!((&r.slang.path, &r.slang.notice), (&w.real.path, &None));
}
