//! Headless GPU tests on a software (CPU) adapter. Each test prints a skip message and passes when
//! no adapter exists. Set `RTLV_SNAP_DIR=<dir>` to write the snapshot PNGs.
//! Set `RTLV_GPU=1` to use a hardware adapter instead of the software fallback.

use glam::Vec2;
use rtlv_render::demo::{self, DemoConfig};
use rtlv_render::lod::kind;
use rtlv_render::{Camera, FrameOptions, Id, Lod, Renderer, Scene, Theme};

const W: u32 = 960;
const H: u32 = 540;

fn headless(w: u32, h: u32) -> Option<Renderer> {
    let software = std::env::var("RTLV_GPU").is_err();
    match Renderer::new_headless(w, h, software) {
        Ok(r) => {
            eprintln!("adapter: {}", r.adapter_info);
            Some(r)
        }
        Err(e) => {
            eprintln!("SKIPPED: no wgpu adapter available ({e})");
            None
        }
    }
}

fn dive_l2(scene: &Scene, cam: &mut Camera) -> usize {
    let l1 = scene.modules[scene.root()].children[0];
    let l2 = scene.modules[l1].children[0];
    assert!(cam.dive_to(scene, scene.modules[l2].id));
    while cam.is_animating() {
        cam.update(0.05);
    }
    l2
}

fn save_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let Ok(dir) = std::env::var("RTLV_SNAP_DIR") else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn mean_luma(rgba: &[u8]) -> f32 {
    let n = rgba.len() / 4;
    rgba.chunks_exact(4)
        .map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
        .sum::<f32>()
        / n as f32
}

fn distinct_pixels(rgba: &[u8], bg: [u8; 4]) -> usize {
    rgba.chunks_exact(4)
        .filter(|p| (0..3).any(|i| (p[i] as i32 - bg[i] as i32).abs() > 6))
        .count()
}

fn bg_bytes(t: &Theme) -> [u8; 4] {
    [
        (t.bg[0] * 255.0).round() as u8,
        (t.bg[1] * 255.0).round() as u8,
        (t.bg[2] * 255.0).round() as u8,
        255,
    ]
}

#[test]
fn snapshots_per_theme_and_lod() {
    let Some(mut r) = headless(W, H) else { return };
    let scene = demo::build(&DemoConfig::standard());
    let cam = Camera::new(&scene, [W as f32, H as f32]);
    let mut means = Vec::new();
    for theme in [Theme::dark(), Theme::light()] {
        let bg = bg_bytes(&theme);
        // Natural overview (root children, far LOD, nothing forced).
        r.options = FrameOptions::default();
        r.render(&scene, &cam, &theme).unwrap();
        let img = r.read_rgba().unwrap();
        assert_eq!(
            &img[0..4],
            &bg,
            "{}: corner pixel is the background",
            theme.name
        );
        assert!(
            distinct_pixels(&img, bg) > 2000,
            "{}: overview has content",
            theme.name
        );
        save_png(&format!("{}-overview", theme.name), W, H, &img);
        means.push(mean_luma(&img));

        // Forced LODs on an L2 module.
        let mut c2 = cam.clone();
        dive_l2(&scene, &mut c2);
        let mut counts = Vec::new();
        let mut imgs = Vec::new();
        for (lod, name) in [(Lod::Far, "far"), (Lod::Mid, "mid"), (Lod::Near, "near")] {
            r.options = FrameOptions {
                forced_lod: Some(lod),
                ..Default::default()
            };
            r.render(&scene, &c2, &theme).unwrap();
            let img = r.read_rgba().unwrap();
            assert!(
                distinct_pixels(&img, bg) > 2000,
                "{} {name}: has content",
                theme.name
            );
            save_png(&format!("{}-{name}", theme.name), W, H, &img);
            counts.push(r.stats().visible_prims);
            imgs.push(img);
        }
        assert_ne!(imgs[0], imgs[1], "{}: far and mid differ", theme.name);
        assert_ne!(imgs[1], imgs[2], "{}: mid and near differ", theme.name);
        assert!(
            counts[2] > counts[0],
            "near shows more primitives than far: {counts:?}"
        );

        // Natural near view: zoom into a few leaves.
        let mut c3 = c2.clone();
        c3.zoom_at(Vec2::new(W as f32 * 0.3, H as f32 * 0.4), 7.0);
        r.options = FrameOptions::default();
        r.render(&scene, &c3, &theme).unwrap();
        let img = r.read_rgba().unwrap();
        save_png(&format!("{}-zoomed", theme.name), W, H, &img);
        assert!(distinct_pixels(&img, bg) > 2000);
    }
    assert!(
        means[0] < means[1],
        "dark overview is darker than light: {means:?}"
    );
}

#[test]
fn theme_crossfade_frame_is_between_endpoints() {
    let Some(mut r) = headless(320, 180) else {
        return;
    };
    let scene = demo::build(&DemoConfig::small());
    let cam = Camera::new(&scene, [320.0, 180.0]);
    r.render(&scene, &cam, &Theme::dark()).unwrap();
    let d = mean_luma(&r.read_rgba().unwrap());
    r.render(&scene, &cam, &Theme::light()).unwrap();
    let l = mean_luma(&r.read_rgba().unwrap());
    r.render(
        &scene,
        &cam,
        &Theme::lerp(&Theme::dark(), &Theme::light(), 0.5),
    )
    .unwrap();
    let m = mean_luma(&r.read_rgba().unwrap());
    assert!(d < m && m < l, "{d} < {m} < {l}");
}

fn pixel(cam: &Camera, p: [f32; 4]) -> Vec2 {
    cam.project(Vec2::new(p[0] + p[2] * 0.5, p[1] + p[3] * 0.5))
}

#[test]
fn picking_grid_returns_correct_ids_at_every_lod() {
    let Some(mut r) = headless(W, H) else { return };
    let scene = demo::build(&DemoConfig::standard());
    let mut cam = Camera::new(&scene, [W as f32, H as f32]);
    let l2 = dive_l2(&scene, &mut cam);
    let theme = Theme::dark();
    let inside = |p: Vec2| p.x > 2.0 && p.y > 2.0 && p.x < W as f32 - 2.0 && p.y < H as f32 - 2.0;
    for lod in [Lod::Far, Lod::Mid, Lod::Near] {
        r.options = FrameOptions {
            forced_lod: Some(lod),
            ..Default::default()
        };
        r.render(&scene, &cam, &theme).unwrap();

        // Every leaf box (pick its body, below the header) returns its module id.
        let mut checked = 0;
        for &c in &scene.modules[l2].children {
            let m = &scene.modules[c];
            let body = [
                m.rect[0] + m.rect[2] * 0.5,
                m.rect[1] + m.rect[3] * 0.62,
                0.0,
                0.0,
            ];
            let p = cam.project(Vec2::new(body[0], body[1]));
            if !inside(p) {
                continue;
            }
            assert_eq!(
                r.pick(p.x, p.y),
                Some(m.id),
                "{lod:?}: leaf {} at {p}",
                m.name
            );
            checked += 1;
        }
        assert!(checked >= 15, "{lod:?}: only {checked} leaves in view");

        // Port / bundle items, only when their LOD is active.
        let (mut ok, mut total) = (0, 0);
        for rc in scene.rects.iter().filter(|rc| rc.owner as usize == l2) {
            let want = matches!(
                (lod, rc.kind as u32),
                (Lod::Near, kind::PORT) | (Lod::Mid | Lod::Far, kind::BUNDLE)
            );
            if !want {
                continue;
            }
            let p = pixel(&cam, rc.rect);
            if !inside(p) || rc.rect[2] * cam.zoom < 2.5 {
                continue;
            }
            total += 1;
            if r.pick(p.x, p.y) == Some(Id(rc.id)) {
                ok += 1;
            }
        }
        // bundle sockets exist at every LOD (ADR-0007), single ports only near
        assert!(total >= 5, "{lod:?}: {total} candidates");
        assert!(
            ok as f32 >= total as f32 * 0.97,
            "{lod:?}: ports/bundles {ok}/{total}"
        );
        let want_kinds: &[u32] = match lod {
            Lod::Near => &[kind::SIGNAL_EDGE],
            Lod::Mid | Lod::Far => &[kind::BUNDLE_EDGE],
        };
        if !want_kinds.is_empty() {
            let (mut ok, mut total) = (0, 0);
            for e in scene.edges.iter().filter(|e| {
                e.owner as usize == l2
                    && want_kinds.contains(&(e.kind as u32))
                    && e.shape != rtlv_render::scene::seg::ARC
            }) {
                let len = (e.p[2] - e.p[0]).abs() + (e.p[3] - e.p[1]).abs();
                if len * cam.zoom < 12.0 {
                    continue;
                }
                let mid = Vec2::new((e.p[0] + e.p[2]) * 0.5, (e.p[1] + e.p[3]) * 0.5);
                let p = cam.project(mid);
                if !inside(p) {
                    continue;
                }
                total += 1;
                if r.pick(p.x, p.y) == Some(Id(e.id)) {
                    ok += 1;
                }
            }
            assert!(total >= 5, "{lod:?}: {total} edge candidates");
            // Misses are other wires crossing the probe point.
            assert!(
                ok as f32 >= total as f32 * 0.8,
                "{lod:?}: edges {ok}/{total}"
            );
        }

        // Corner: only translucent ancestor layers are behind it (or nothing).
        if let Some(i) = r.pick(1.0, 1.0) {
            let m = scene.module_of(i).unwrap();
            assert!(scene.path_to(l2).contains(&m), "corner picked {m}");
        }
        assert_eq!(r.pick(-5.0, 10.0), None);
    }
}

#[test]
fn selection_api_roundtrip() {
    let Some(mut r) = headless(320, 180) else {
        return;
    };
    assert_eq!(r.selection(), None);
    r.select(Some(Id(7)));
    assert_eq!(r.selection(), Some(Id(7)));
    r.select(None);
    assert_eq!(r.selection(), None);
}

#[test]
fn frame_time_smoke_bench() {
    let Some(mut r) = headless(640, 360) else {
        return;
    };
    let scene = demo::build(&DemoConfig::stress());
    assert!(scene.instance_count() > 100_000);
    let cam = Camera::new(&scene, [640.0, 360.0]);
    r.options = FrameOptions {
        forced_lod: Some(Lod::Near),
        show_all: true,
        ..Default::default()
    };
    let theme = Theme::dark();
    r.render(&scene, &cam, &theme).unwrap(); // upload + warm-up
    let n = 3;
    let t = std::time::Instant::now();
    for _ in 0..n {
        r.render(&scene, &cam, &theme).unwrap();
        let _ = r.pick(320.0, 180.0);
    }
    let per = t.elapsed().as_secs_f32() * 1000.0 / n as f32;
    let st = r.stats();
    eprintln!(
        "bench (software adapter, NOT representative of a GPU): {per:.1} ms/frame+pick, visible primitives {}, draw calls {}",
        st.visible_prims, st.draw_calls
    );
    assert!(st.visible_prims >= 100_000, "{}", st.visible_prims);
    assert!(per.is_finite() && per < 60_000.0);
}
