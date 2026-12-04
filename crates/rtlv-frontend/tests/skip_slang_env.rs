//! T10: environment variables and the slang binary are inputs of the skip decision.
//! A single test in its own process, because it changes the environment.
use rtlv_frontend::*;
use std::time::Duration;

#[cfg(unix)]
#[test]
fn environment_and_slang_binary_are_inputs() {
    use std::os::unix::fs::PermissionsExt;
    let Ok(real) = SlangRunner::locate() else {
        eprintln!("SKIP: slang not available");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let p = |n: &str| dir.path().join(n);
    for (d, w) in [("a", 2), ("b", 7)] {
        std::fs::create_dir(p(d)).unwrap();
        let src = format!("module top; logic [{}:0] s; endmodule\n", w - 1);
        std::fs::write(p(d).join("top.sv"), src).unwrap();
    }
    std::fs::write(p("l.f"), "${RTLV_T10_SRC}/top.sv\n").unwrap();
    let script = format!("#!/bin/sh\nexec '{}' \"$@\"\n", real.path.display());
    std::fs::write(p("slang"), &script).unwrap();
    std::fs::set_permissions(p("slang"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: this is the only test of this binary; no other thread uses the environment.
    let set = |k: &str, v: &std::path::Path| unsafe { std::env::set_var(k, v) };
    set("RTLV_SLANG", &p("slang"));
    // about stock slang: a helper found in `target/` would be what runs
    set("RTLV_SLANG_HELPER", std::path::Path::new("off"));
    set("RTLV_T10_SRC", &p("a"));
    std::thread::sleep(Duration::from_millis(100));

    let cfg = SlangConfig {
        filelists: vec![p("l.f")],
        top: Some("top".into()),
        ..Default::default()
    };
    let run = || build_design_incremental_reported(&cfg, &p("cache"), false).unwrap();
    let reason = || match run().1 {
        SlangUse::Ran {
            reason,
            not_cached: None,
        } => reason,
        other => panic!("{other:?}"),
    };
    let cold = reason();
    assert!(cold.contains("manifest"), "{cold}");
    assert_eq!(run().1, SlangUse::Skipped);

    set("RTLV_T10_SRC", &p("b"));
    std::thread::sleep(Duration::from_millis(2100));
    let r = reason();
    assert!(r.contains("RTLV_T10_SRC"), "{r}");
    assert_eq!(run().1, SlangUse::Skipped);

    std::fs::write(p("slang"), format!("{script}# upgraded\n")).unwrap();
    let r = reason();
    assert!(r.contains("slang binary"), "{r}");
    assert_eq!(run().1, SlangUse::Skipped);
}
