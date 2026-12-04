//! T30: a live session hands freed memory back after its builds. In a binary of its own: the
//! count of releases is per process, so nothing else here may ask for one.

use std::time::{Duration, Instant};

use rtlv_app::app::App;
use rtlv_app::canvas::FakeCanvas;
use rtlv_app::memory;
use rtlv_app::pipeline::Source;
use rtlv_app::state::Session;

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let t = Instant::now();
    while !done() {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Every finished live build releases, also one that shows nothing new.
#[test]
fn a_finished_live_build_releases_memory() {
    let tmp = tempfile::tempdir().unwrap();
    let canvas = FakeCanvas::default();
    let mut h = egui_kittest::Harness::builder().build_state(
        |ctx, app: &mut App| app.ui(ctx),
        App::new(Box::new(canvas), Session::default(), None),
    );
    let done = memory::releases();
    let ctx = h.ctx.clone();
    // a build that fails: there is no such file
    h.state_mut().start(
        &ctx,
        Source::Sv {
            files: vec![tmp.path().join("missing.sv")],
            filelists: Vec::new(),
            incdirs: Vec::new(),
            defines: Vec::new(),
            top: "top".into(),
            cache: tmp.path().join("cache"),
        },
    );
    until("a release", || {
        h.step();
        h.state().live_info().is_some_and(|i| !i.building) && memory::releases() > done
    });
}
