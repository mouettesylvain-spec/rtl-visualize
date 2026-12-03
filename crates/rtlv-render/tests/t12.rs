//! Multi-selection, rubber band and live (drag) frames on a headless software adapter.
use std::collections::HashSet;

use rtlv_render::demo::{self, DemoConfig};
use rtlv_render::lod::kind;
use rtlv_render::scene::{ItemKind, RectInst, style};
use rtlv_render::{Camera, Id, Renderer, Scene, Theme};

const W: u32 = 960;
const H: u32 = 540;

fn headless() -> Option<Renderer> {
    match Renderer::new_headless(W, H, std::env::var("RTLV_GPU").is_err()) {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("SKIPPED: no wgpu adapter available ({e})");
            None
        }
    }
}

fn changed(a: &[u8], b: &[u8], rect: [f32; 4]) -> usize {
    let mut n = 0;
    for y in rect[1].max(0.0) as u32..((rect[1] + rect[3]) as u32).min(H) {
        for x in rect[0].max(0.0) as u32..((rect[0] + rect[2]) as u32).min(W) {
            let i = ((y * W + x) * 4) as usize;
            n += (0..3).any(|k| a[i + k].abs_diff(b[i + k]) > 8) as usize;
        }
    }
    n
}

#[test]
fn multi_selection_marks_every_item_and_rubber_band_is_drawn() {
    let Some(mut r) = headless() else { return };
    r.set_transitions_enabled(false);
    let s = demo::build(&DemoConfig::small());
    let cam = Camera::new(&s, [W as f32, H as f32]);
    let theme = Theme::dark();
    let shot = |r: &mut Renderer| {
        r.render(&s, &cam, &theme).unwrap();
        r.read_rgba().unwrap()
    };
    let base = shot(&mut r);
    let boxes: Vec<(Id, [f32; 4])> = s.modules[s.root()]
        .children
        .iter()
        .take(3)
        .map(|&m| {
            let q = s.modules[m].rect;
            let p = cam.project(glam::Vec2::new(q[0], q[1]));
            let rect = [
                p.x - 8.0,
                p.y - 8.0,
                q[2] * cam.zoom + 16.0,
                q[3] * cam.zoom + 16.0,
            ];
            (s.modules[m].id, rect)
        })
        .collect();
    let set: HashSet<Id> = boxes[..2].iter().map(|b| b.0).collect();
    r.set_selection_set(&set);
    assert!(r.is_animating(), "a new set asks for a frame");
    let marked = shot(&mut r);
    assert!(changed(&base, &marked, boxes[0].1) > 100);
    assert!(changed(&base, &marked, boxes[1].1) > 100);
    assert!(!r.is_animating());
    // ids of any size fit the bit table
    let mut big = set.clone();
    big.insert(Id(100_000));
    r.set_selection_set(&big);
    assert_eq!(changed(&marked, &shot(&mut r), [0.0, 0.0, 960.0, 540.0]), 0);
    r.set_selection_set(&HashSet::new());
    assert_eq!(changed(&base, &shot(&mut r), [0.0, 0.0, 960.0, 540.0]), 0);

    // dragged up and to the left
    r.set_rubber_band(Some([300.0, 200.0, -200.0, -120.0]));
    let band = shot(&mut r);
    assert!(changed(&base, &band, [100.0, 80.0, 200.0, 120.0]) > 200 * 120 / 2);
    assert_eq!(changed(&base, &band, [320.0, 220.0, 600.0, 300.0]), 0);
    r.set_rubber_band(None);
    assert_eq!(changed(&base, &shot(&mut r), [0.0, 0.0, 960.0, 540.0]), 0);
}

#[test]
fn live_frames_are_not_morphed() {
    let Some(mut r) = headless() else { return };
    let a = demo::build(&DemoConfig::small());
    let cam = Camera::new(&a, [W as f32, H as f32]);
    let theme = Theme::dark();
    r.render(&a, &cam, &theme).unwrap();
    let mut b = a.clone();
    b.generation += 1_000_000;
    b.live = true;
    r.render(&b, &cam, &theme).unwrap();
    assert!(!r.is_animating(), "a drag frame is shown as it is");
    let mut c = b.clone();
    c.generation += 1;
    c.live = false;
    r.render(&c, &cam, &theme).unwrap();
    assert!(r.is_animating(), "other rebuilds still animate");
}

#[test]
fn fit_legible_stops_at_the_legible_zoom_and_centres() {
    let mut s = demo::build(&DemoConfig::small());
    let r = s.modules[s.root()].rect;
    let view = [400.0, 300.0];
    let fit = Camera::new(&s, view).fit_zoom(r);
    for (floor, all) in [(0.0, true), (fit * 0.5, true), (fit * 3.0, false)] {
        s.legible_zoom = floor;
        let mut cam = Camera::with_pixels_per_point(&s, view, 1.0);
        cam.zoom *= 0.5;
        assert_eq!(cam.fit_legible(&s), all);
        while cam.update(0.05) {}
        let want = if all { cam.fit_zoom(r) } else { floor };
        assert!((cam.zoom - want).abs() / want < 1e-3, "{} {want}", cam.zoom);
        let centre = glam::Vec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        assert!((cam.target - centre).length() < 0.5);
    }
}

#[test]
fn a_boundary_pin_leaves_with_its_tag() {
    let Some(mut r) = headless() else { return };
    r.set_transitions_enabled(false);
    let mut shot = |param: f32, zoom: f32| {
        let mut s = Scene::new();
        let top = s.add_module("top", None, 0, [0.0, 0.0, 4000.0, 2000.0]);
        let root = s.add_module("r", Some(top), 1, [0.0, 0.0, 4000.0, 2000.0]);
        let id = s.new_item(ItemKind::Port, "p", root);
        s.push_rect(RectInst {
            rect: [1960.0, 960.0, 80.0, 80.0],
            radius: 40.0,
            layer: 2.0,
            kind: kind::BOX as f32,
            style: style::PORT,
            id: id.0,
            owner: root as u32,
            param,
            ..Default::default()
        });
        s.finish();
        let mut cam = Camera::new(&s, [W as f32, H as f32]);
        cam.zoom = zoom;
        r.render(&s, &cam, &Theme::dark()).unwrap();
        r.read_rgba().unwrap()
    };
    let all = [0.0, 0.0, W as f32, H as f32];
    // a 34 unit tag is hidden at 0.15 and shown at 0.3
    assert!(changed(&shot(0.0, 0.15), &shot(34.0, 0.15), all) > 20);
    assert_eq!(changed(&shot(0.0, 0.3), &shot(34.0, 0.3), all), 0);
}
