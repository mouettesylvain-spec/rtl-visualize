//! The status strip says which slang built the view, and why a helper was not used. Its own test
//! binary: helper discovery reads the process environment. Skipped without slang.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::FakeCanvas;
use rtlv_app::pipeline::Source;
use rtlv_app::state::Session;
use rtlv_frontend::SlangRunner;

#[test]
fn a_helper_that_cannot_be_used_is_reported_in_the_strip() {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("rtlv-slang");
    std::fs::write(
        &helper,
        "#!/bin/sh\nprintf 'slang version 0.0\\nrtlv protocol 999\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: the only test of this binary, before it starts any thread.
    unsafe { std::env::set_var("RTLV_SLANG_HELPER", &helper) };
    let top = dir.path().join("top.sv");
    std::fs::write(&top, "module top (input logic a);\nendmodule\n").unwrap();

    let app = App::new(Box::new(FakeCanvas::default()), Session::default(), None);
    let mut h = Harness::builder()
        .with_size(vec2(1500.0, 900.0))
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    let ctx = h.ctx.clone();
    h.state_mut().start(
        &ctx,
        Source::Sv {
            files: vec![top],
            filelists: Vec::new(),
            incdirs: Vec::new(),
            defines: Vec::new(),
            top: "top".into(),
            cache: dir.path().join("cache"),
        },
    );
    let t = Instant::now();
    while !h.state().is_ready() {
        assert!(t.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.run_steps(3);
    let slang = h.state().live_info().unwrap().slang.expect("slang");
    let notice = slang.notice.expect("a fallback notice");
    assert!(notice.contains("not used"), "{notice}");
    h.get_by_label_contains(&slang.version);
    h.get_by_label_contains("not used");
}
