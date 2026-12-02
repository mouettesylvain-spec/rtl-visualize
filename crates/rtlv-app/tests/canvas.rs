//! The production canvas (camera, input, motion, repaint behaviour) driven headless through
//! `RenderCanvas::headless`: resize / fullscreen, inertia, wheel zoom, flights, idling.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, ViewportCommand, pos2, vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rtlv_app::app::App;
use rtlv_app::canvas::{RenderCanvas, ViewInfo};
use rtlv_app::state::{Action, Session, ThemePref};
use rtlv_db::Design;
use rtlv_frontend::{SlangConfig, SlangRunner, build_design};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

struct Built {
    _dir: tempfile::TempDir,
    index: PathBuf,
}

fn hier() -> Option<Built> {
    build(vec![fixtures().join("hier.sv")], "top")
}

/// Wide enough that fitting it is never capped by the maximum fit zoom.
fn mini_riscv() -> Option<Built> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(fixtures().join("mini_riscv"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sv"))
        .collect();
    files.sort();
    build(files, "rv_top")
}

fn build(files: Vec<PathBuf>, top: &str) -> Option<Built> {
    if let Err(e) = SlangRunner::locate() {
        eprintln!("SKIP: slang not available ({e})");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = build_design(
        &SlangConfig {
            files,
            top: Some(top.into()),
            ..Default::default()
        },
        dir.path(),
    )
    .expect("build_design");
    Some(Built {
        index: out.index_path,
        _dir: dir,
    })
}

struct Rig {
    h: Harness<'static, App>,
}

fn rig_with(ppp: f32) -> Rig {
    let app = App::new(Box::new(RenderCanvas::headless()), Session::default(), None);
    let h = Harness::builder()
        .with_size(vec2(1400.0, 850.0))
        .with_pixels_per_point(ppp)
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(600)
        .build_state(|ctx, app: &mut App| app.ui(ctx), app);
    Rig { h }
}

impl Rig {
    fn attach(&mut self, index: &Path) {
        let d = Arc::new(Design::open(index).unwrap());
        let ctx = self.h.ctx.clone();
        self.h.state_mut().attach_design(&ctx, d);
        self.settle();
    }
    /// Finish background work, then run until the UI stops asking for frames.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.h.run_steps(2);
            self.h.state_mut().settle(Duration::from_secs(10));
        }
        self.idle();
    }
    /// Panics if the app keeps requesting repaints.
    fn idle(&mut self) -> u64 {
        self.h
            .try_run()
            .unwrap_or_else(|e| panic!("the UI must come to rest: {e}"))
    }
    fn view(&self) -> ViewInfo {
        self.h.state().view_info().expect("camera")
    }
    fn event(&mut self, e: Event) {
        self.h.input_mut().events.push(e);
        self.h.step();
    }
    fn move_to(&mut self, p: Pos2) {
        self.event(Event::PointerMoved(p));
    }
    fn button(&mut self, p: Pos2, pressed: bool) {
        self.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    fn wheel(&mut self, p: Pos2, lines: f32) {
        self.move_to(p);
        self.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, lines),
            modifiers: Modifiers::NONE,
        });
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= b.abs() * 0.01 + 1e-3
}

/// Regression: after maximize / fullscreen the picture stayed at the initial window's size.
#[test]
fn resize_makes_canvas_and_picture_follow_the_window() {
    let Some(b) = mini_riscv() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    let small = r.view();
    assert!(
        small.following_fit && close(small.zoom, small.fit_zoom),
        "{small:?}"
    );
    r.h.set_size(vec2(2560.0, 1440.0));
    r.idle();
    let big = r.view();
    assert!(
        close(big.viewport_px[0] - small.viewport_px[0], 1160.0),
        "canvas takes all the new width: {small:?} {big:?}"
    );
    assert!(close(big.viewport_px[1] - small.viewport_px[1], 590.0));
    assert!(close(big.zoom, big.fit_zoom), "picture refitted: {big:?}");
    assert!(big.zoom > small.zoom, "{small:?} {big:?}");
    // and back
    r.h.set_size(vec2(1400.0, 850.0));
    r.idle();
    assert!(close(r.view().zoom, small.zoom));
    // once the user chose a view, a resize keeps it (only the canvas grows)
    r.h.press_key(Key::Plus);
    r.idle();
    let mine = r.view();
    assert!(!mine.following_fit && mine.zoom > small.zoom);
    r.h.set_size(vec2(2000.0, 1100.0));
    r.idle();
    let after = r.view();
    assert!(close(after.zoom, mine.zoom) && after.viewport_px[0] > mine.viewport_px[0]);
    assert_eq!(after.target, mine.target);
    // F fits again
    r.h.press_key(Key::F);
    r.idle();
    assert!(r.view().following_fit && close(r.view().zoom, r.view().fit_zoom));
}

#[test]
fn two_pixels_per_point_doubles_the_canvas_pixels_not_the_logical_zoom() {
    let Some(b) = hier() else { return };
    let mut one = rig_with(1.0);
    one.attach(&b.index);
    let mut two = rig_with(2.0);
    two.attach(&b.index);
    let (a, c) = (one.view(), two.view());
    assert!(
        close(c.viewport_px[0], 2.0 * a.viewport_px[0]),
        "{a:?} {c:?}"
    );
    assert!(close(c.zoom, a.zoom), "{a:?} {c:?}");
}

#[test]
fn resting_pointer_and_idle_canvas_request_no_frames() {
    let Some(b) = hier() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    assert!(!r.view().animating);
    r.move_to(pos2(600.0, 400.0));
    assert!(r.idle() < 40);
    assert!(r.idle() <= 1, "nothing changed: nothing to draw");
}

#[test]
fn drag_pans_with_inertia_that_dies_out() {
    let Some(b) = hier() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    let start = r.view();
    let mut p = pos2(700.0, 300.0);
    r.move_to(p);
    r.button(p, true);
    for _ in 0..6 {
        p.x -= 30.0;
        r.move_to(p);
    }
    r.button(p, false);
    let released = r.view();
    assert!(
        released.target[0] > start.target[0],
        "content follows the pointer"
    );
    assert!(released.animating, "keeps gliding: {released:?}");
    r.idle();
    let rest = r.view();
    assert!(!rest.animating && rest.target[0] > released.target[0] + 1.0);
    assert!(!rest.following_fit);
    // a drag held still before release does not fling
    r.move_to(p);
    r.button(p, true);
    for _ in 0..4 {
        p.x += 25.0;
        r.move_to(p);
    }
    for _ in 0..20 {
        r.h.step();
    }
    r.button(p, false);
    assert!(!r.view().animating, "{:?}", r.view());
}

#[test]
fn wheel_zooms_smoothly_at_the_cursor() {
    let Some(b) = hier() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    let start = r.view();
    // empty canvas corner, so that zooming cannot dive anywhere
    r.wheel(pos2(280.0, 90.0), 2.0);
    r.h.step();
    let mid = r.view();
    assert!(mid.animating && mid.zoom > start.zoom, "{mid:?}");
    r.idle();
    let end = r.view();
    assert!(end.zoom > mid.zoom && !end.animating);
    assert!(
        end.target[0] < start.target[0],
        "zooms toward the cursor (left)"
    );
    assert!(
        end.target[1] < start.target[1],
        "zooms toward the cursor (up)"
    );
}

#[test]
fn zooming_into_a_box_dives_and_zooming_out_goes_up() {
    let Some(b) = hier() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    // frame u_mid, then wheel into it
    r.h.get_by_label("u_mid").click();
    r.settle();
    assert!(r.h.state().state.focus().is_empty());
    // the flown-to box sits in the middle of the canvas
    let centre = pos2(
        228.0 + r.view().viewport_px[0] / 2.0,
        46.0 + r.view().viewport_px[1] / 2.0,
    );
    for _ in 0..40 {
        if !r.h.state().state.focus().is_empty() {
            break;
        }
        r.wheel(centre, 1.0);
        r.h.run_steps(8);
    }
    assert_eq!(
        r.h.state().state.focus().len(),
        1,
        "dived by zooming: {:?}",
        r.view()
    );
    r.settle();
    assert!(r.view().following_fit && close(r.view().zoom, r.view().fit_zoom));
    for _ in 0..40 {
        if r.h.state().state.focus().is_empty() {
            break;
        }
        r.wheel(centre, -1.0);
        r.h.run_steps(8);
    }
    assert!(
        r.h.state().state.focus().is_empty(),
        "went up by zooming out"
    );
    r.settle();
}

#[test]
fn dive_and_up_are_animated_flights() {
    let Some(b) = hier() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    for action in [Action::Dive(vec![0]), Action::Up] {
        r.h.state_mut().dispatch(action);
        r.h.state_mut().settle(Duration::from_secs(10));
        r.h.step();
        assert!(r.view().animating, "flight in progress: {:?}", r.view());
        r.settle();
        assert!(!r.view().animating);
    }
}

#[test]
fn keys_and_floating_controls_drive_the_camera() {
    let Some(b) = hier() else { return };
    let mut r = rig_with(1.0);
    r.attach(&b.index);
    let z0 = r.view().zoom;
    r.h.get_by_label("Zoom in (+)").click();
    r.idle();
    let z1 = r.view().zoom;
    assert!(z1 > z0 * 1.2);
    r.h.press_key(Key::Minus);
    r.idle();
    assert!(close(r.view().zoom, z0));
    r.h.press_key(Key::Num0);
    r.idle();
    assert!(close(r.view().zoom, 1.0), "{:?}", r.view());
    let t = r.view().target;
    r.h.press_key(Key::ArrowRight);
    r.idle();
    assert!(r.view().target[0] > t[0]);
    r.h.get_by_label("Fit to window (F)").click();
    r.idle();
    assert!(close(r.view().zoom, z0));
    r.h.input_mut().events.push(Event::Key {
        key: Key::F11,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    r.h.step();
    let cmds: Vec<ViewportCommand> = r.h.output().viewport_output[&egui::ViewportId::ROOT]
        .commands
        .clone();
    assert!(
        cmds.contains(&ViewportCommand::Fullscreen(true)),
        "{cmds:?}"
    );
}

#[test]
fn own_window_frame_buttons_send_window_commands() {
    let mut r = rig_with(1.0);
    r.h.run_steps(2);
    assert!(
        r.h.query_by_label("Close window").is_none(),
        "system frame by default"
    );
    r.h.state_mut().custom_frame = true;
    r.h.run_steps(2);
    for (label, want) in [
        ("Maximize window", ViewportCommand::Maximized(true)),
        ("Minimize window", ViewportCommand::Minimized(true)),
        ("Close window", ViewportCommand::Close),
    ] {
        r.h.get_by_label(label).click();
        let mut seen = Vec::new();
        for _ in 0..3 {
            r.h.step();
            seen.extend(
                r.h.output().viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .clone(),
            );
        }
        assert!(seen.contains(&want), "{label}: {seen:?}");
    }
}

#[test]
fn theme_crossfade_ends() {
    let mut r = rig_with(1.0);
    r.h.state_mut().dispatch(Action::SetTheme(ThemePref::Light));
    r.idle();
    assert!(!r.h.ctx.style().visuals.dark_mode);
    r.h.state_mut().dispatch(Action::SetTheme(ThemePref::Dark));
    r.h.step();
    assert!(r.idle() > 2, "fades over several frames");
    assert!(r.h.ctx.style().visuals.dark_mode);
}
