//! T29: the limits can be set from the environment. One test only: it changes the
//! environment of its process.
#![cfg(target_os = "linux")]

use rtlv_frontend::*;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

#[test]
fn limits_are_overridable_and_apply_to_batch_and_live() {
    let d = tempfile::tempdir().unwrap();
    let fake = d.path().join("slang");
    let script = |body: &str| {
        std::fs::write(
            &fake,
            format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo fake; exit 0; }}\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let src = d.path().join("top.sv");
    std::fs::write(&src, "module top; endmodule\n").unwrap();
    let config = SlangConfig {
        files: vec![src],
        top: Some("top".into()),
        ..Default::default()
    };
    // (variable, value, slang's stand-in, what the report says)
    let cases = [
        (
            "RTLV_SLANG_TIMEOUT_SECS",
            "1",
            "sleep 30",
            "running for 1 s",
        ),
        (
            "RTLV_SLANG_MAX_MEMORY_MB",
            "64",
            // at most 300 MB should the limit not work
            "{ head -c 300000000 /dev/zero; sleep 20; } | tail -n 1 >/dev/null",
            "(limit 64 MB",
        ),
    ];
    for (var, value, body, said) in cases {
        script(body);
        // SAFETY: the only test of this binary; no other thread reads the environment.
        unsafe { std::env::set_var(var, value) };
        let t = Instant::now();
        let runner = SlangRunner::at(fake.clone()).unwrap();
        let e = runner.run_ast_json(&config).expect_err("batch");
        assert!(e.to_string().contains(said), "{e}");
        let mut b = LiveBuilder::new(LiveOptions {
            config: config.clone(),
            cache_root: d.path().join("cache"),
            ..Default::default()
        })
        .unwrap();
        b.set_slang_path(Some(fake.clone()));
        let f = b.build(&CancelToken::new()).expect_err("live");
        assert!(f.diagnostics[0].msg.contains(said), "{f}");
        assert!(t.elapsed() < Duration::from_secs(15), "{:?}", t.elapsed());
        // SAFETY: as above.
        unsafe { std::env::remove_var(var) };
    }
}
