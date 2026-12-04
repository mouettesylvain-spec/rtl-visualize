//! T19 headless tests: held item through the swap morph, "new" marker in both themes and at
//! every LOD, idle after the fade. Each test skips (with a message) when no wgpu adapter is
//! available. `RTLV_SNAP_DIR=<dir>` writes the images.

use glam::Vec2;
use rtlv_render::demo::{self, DemoConfig};
use rtlv_render::lod::kind;
use rtlv_render::marker::{HOLD_SECS, MARK_SECS};
use rtlv_render::scene::{ItemKind, RectInst, style};
use rtlv_render::{Camera, FrameOptions, Id, Lod, Renderer, Scene, Theme};
use std::collections::HashSet;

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

fn save_png(name: &str, rgba: &[u8]) {
    let Ok(dir) = std::env::var("RTLV_SNAP_DIR") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn diff(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 8))
        .count()
}

fn shot(r: &mut Renderer, s: &Scene, cam: &Camera, theme: &Theme) -> Vec<u8> {
    r.render(s, cam, theme).unwrap();
    r.read_rgba().unwrap()
}

/// Centroid of the pixels of the pure-red swatch.
fn red_centre(img: &[u8]) -> Vec2 {
    let (mut sum, mut n) = (Vec2::ZERO, 0.0);
    for (i, p) in img.chunks_exact(4).enumerate() {
        if p[0] > 200 && p[1] < 80 && p[2] < 80 {
            let i = i as u32;
            sum += Vec2::new((i % W) as f32 + 0.5, (i / W) as f32 + 0.5);
            n += 1.0;
        }
    }
    assert!(n > 20.0, "swatch visible");
    sum / n
}

/// A version of one module: a keyed round swatch at `at`, plus another keyed box.
fn version(origin: [f64; 2], at: [f32; 2], other: [f32; 2]) -> Scene {
    let mut s = Scene::new();
    s.origin = origin;
    let top = s.add_module("top", None, 0, [0.0, 0.0, 960.0, 540.0]);
    let root = s.add_module("r", Some(top), 1, [0.0, 0.0, 960.0, 540.0]);
    s.set_key(s.modules[root].id, 1);
    for (key, p, st) in [(2, at, style::SWATCH), (3, other, style::CARD)] {
        let id = s.new_item(ItemKind::Port, "p", root);
        s.set_key(id, key);
        s.push_rect(RectInst {
            rect: [p[0], p[1], 40.0, 40.0],
            radius: if st == style::SWATCH { 20.0 } else { 4.0 },
            layer: 2.0,
            kind: kind::BOX as f32,
            // accent 5 is the red of the dark theme
            accent: 37.0,
            style: st,
            param: if st == style::SWATCH { 1.0 } else { 0.0 },
            id: id.0,
            owner: root as u32,
        });
    }
    s.finish();
    s
}

#[test]
fn held_item_stays_put_through_the_morph() {
    let Some(mut r) = headless() else { return };
    let mut theme = Theme::dark();
    theme.accent[5] = [1.0, 0.0, 0.0, 1.0];
    r.options = FrameOptions {
        hide_grid: true,
        ..Default::default()
    };
    let a = version([0.0, 0.0], [300.0, 200.0], [600.0, 300.0]);
    let b = version([30.0, 10.0], [520.0, 340.0], [100.0, 100.0]);
    let mut cam = Camera::new(&a, [W as f32, H as f32]);
    let start = red_centre(&shot(&mut r, &a, &cam, &theme));
    cam.transition_holding(&a, &b, Some(2));
    for p in [0.0, 0.2, 0.5, 0.8, 0.99, 1.0] {
        r.set_transition_progress(Some(p));
        let img = shot(&mut r, &b, &cam, &theme);
        let at = red_centre(&img);
        assert!((at - start).length() <= 2.0, "{p}: {at} vs {start}");
    }
    assert!(!r.is_animating());
    // without a hold the same swap moves it
    let mut cam = Camera::new(&a, [W as f32, H as f32]);
    r.set_transition_progress(None);
    r.set_transitions_enabled(false);
    shot(&mut r, &a, &cam, &theme);
    cam.transition(&a, &b);
    let moved = red_centre(&shot(&mut r, &b, &cam, &theme));
    assert!((moved - start).length() > 50.0);
    // and with transitions off the hold still applies, at once
    let mut cam = Camera::new(&a, [W as f32, H as f32]);
    shot(&mut r, &a, &cam, &theme);
    cam.transition_holding(&a, &b, Some(2));
    assert!((red_centre(&shot(&mut r, &b, &cam, &theme)) - start).length() <= 2.0);
}

/// Items of the focus module of the demo: one box, one wire.
fn picks(s: &Scene) -> HashSet<Id> {
    let m = &s.modules[s.modules[s.root()].children[1]];
    let wire = s
        .edges
        .iter()
        .find(|e| {
            e.id != 0
                && e.owner == s.root() as u32
                && matches!(
                    s.items[e.id as usize].kind,
                    ItemKind::Edge | ItemKind::BundleEdge
                )
        })
        .expect("a wire in the root");
    [m.id, Id(wire.id)].into_iter().collect()
}

#[test]
fn new_marker_in_both_themes_at_every_lod() {
    let Some(mut r) = headless() else { return };
    r.set_transitions_enabled(false);
    let s = demo::build(&DemoConfig::small());
    let cam = Camera::new(&s, [W as f32, H as f32]);
    let ids = picks(&s);
    for theme in [Theme::dark(), Theme::light()] {
        let marker = theme.new_marker().map(|c| (c * 255.0).round() as u8);
        for (lod, name) in [(Lod::Far, "far"), (Lod::Mid, "mid"), (Lod::Near, "near")] {
            r.options = FrameOptions {
                forced_lod: Some(lod),
                ..Default::default()
            };
            r.clear_new_marker();
            let plain = shot(&mut r, &s, &cam, &theme);
            r.set_new_marker(&s, &ids);
            r.set_marker_time(Some(0.0));
            let marked = shot(&mut r, &s, &cam, &theme);
            save_png(&format!("t19-marker-{}-{name}", theme.name), &marked);
            let n = diff(&plain, &marked);
            assert!(n > 400, "{} {name}: {n} px", theme.name);
            let green = marked
                .chunks_exact(4)
                .filter(|p| (0..3).all(|i| p[i].abs_diff(marker[i]) < 10))
                .count();
            assert!(green > 150, "{} {name}: {green}", theme.name);
            // half way through the fade it is weaker, afterwards it is gone
            r.set_marker_time(Some((HOLD_SECS + MARK_SECS) * 0.5));
            let fading = shot(&mut r, &s, &cam, &theme);
            if lod == Lod::Mid {
                save_png(&format!("t19-marker-{}-fading", theme.name), &fading);
            }
            let strong = |img: &[u8]| {
                img.chunks_exact(4)
                    .zip(plain.chunks_exact(4))
                    .map(|(p, q)| (0..3).map(|i| p[i].abs_diff(q[i]) as u64).sum::<u64>())
                    .sum::<u64>()
            };
            assert!(strong(&fading) > 0 && strong(&fading) < strong(&marked) * 7 / 10);
            r.set_marker_time(Some(MARK_SECS));
            assert_eq!(diff(&plain, &shot(&mut r, &s, &cam, &theme)), 0);
            assert!(!r.has_new_marker());
            r.set_marker_time(None);
        }
    }
    // zoomed far out the marked box is tiny but still outlined and tagged
    r.options = FrameOptions::default();
    let mut far = cam.clone();
    far.zoom *= 0.25;
    for theme in [Theme::dark(), Theme::light()] {
        r.clear_new_marker();
        let plain = shot(&mut r, &s, &far, &theme);
        r.set_new_marker(&s, &ids);
        let marked = shot(&mut r, &s, &far, &theme);
        save_png(&format!("t19-marker-{}-zoomed-out", theme.name), &marked);
        assert!(diff(&plain, &marked) > 150);
    }
}

/// Several new ports of one box, seen close up: rows get their tags beside them.
#[test]
fn new_ports_close_up_are_tagged_without_covering_each_other() {
    let Some(mut r) = headless() else { return };
    r.set_transitions_enabled(false);
    let s = demo::build(&DemoConfig::small());
    let mut cam = Camera::new(&s, [W as f32, H as f32]);
    let m = s.modules[s.root()].children[1];
    assert!(cam.dive_to(&s, s.modules[m].id));
    while cam.is_animating() {
        cam.update(0.05);
    }
    cam.zoom *= 0.8;
    let ids: HashSet<Id> = s
        .rects
        .iter()
        .filter(|q| {
            q.id != 0
                && s.items[q.id as usize].module == m
                && matches!(
                    s.items[q.id as usize].kind,
                    ItemKind::Port | ItemKind::Bundle
                )
        })
        .map(|q| Id(q.id))
        .collect();
    assert!(!ids.is_empty(), "the box has ports");
    for theme in [Theme::dark(), Theme::light()] {
        r.clear_new_marker();
        let plain = shot(&mut r, &s, &cam, &theme);
        r.set_new_marker(&s, &ids);
        r.set_marker_time(Some(0.0));
        let marked = shot(&mut r, &s, &cam, &theme);
        save_png(&format!("t19-marker-{}-ports", theme.name), &marked);
        assert!(diff(&plain, &marked) > 100);
    }
}

#[test]
fn renderer_is_idle_after_the_fade() {
    let Some(mut r) = headless() else { return };
    let s = demo::build(&DemoConfig::small());
    let cam = Camera::new(&s, [W as f32, H as f32]);
    let theme = Theme::dark();
    let plain = shot(&mut r, &s, &cam, &theme);
    assert!(!r.is_animating());
    r.set_new_marker(&s, &picks(&s));
    let t0 = std::time::Instant::now();
    assert!(r.is_animating());
    // repaint for as long as the renderer asks, like the app does
    let mut last = Vec::new();
    let mut frames = 0;
    while r.is_animating() {
        last = shot(&mut r, &s, &cam, &theme);
        frames += 1;
        assert!(t0.elapsed().as_secs_f32() < MARK_SECS + 5.0, "never idles");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(t0.elapsed().as_secs_f32() >= MARK_SECS);
    assert!(frames > 5);
    assert_eq!(diff(&plain, &last), 0, "the last frame drawn is clean");
    assert!(!r.has_new_marker() && !r.is_animating() && !cam.is_animating());
    // empty sets mark nothing
    r.set_new_marker(&s, &HashSet::new());
    assert!(!r.has_new_marker());
}
