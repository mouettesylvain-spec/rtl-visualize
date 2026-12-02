//! T5 headless tests: embeddable device, async pick, camera-relative precision, highlight,
//! scene-swap morph. Each test skips (with a message) when no wgpu adapter is available.

use glam::Vec2;
use rtlv_render::demo::{self, DemoConfig};
use rtlv_render::lod::kind;
use rtlv_render::scene::{EdgeInst, ItemKind, RectInst, TextRun};
use rtlv_render::{Camera, FrameOptions, Id, Lod, Renderer, Scene, Theme};
use std::collections::HashSet;
use std::sync::Arc;

fn headless(w: u32, h: u32) -> Option<Renderer> {
    let software = std::env::var("RTLV_GPU").is_err();
    match Renderer::new_headless(w, h, software) {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("SKIPPED: no wgpu adapter available ({e})");
            None
        }
    }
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

fn diff_pixels(a: &[u8], b: &[u8], tol: i32) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(p, q)| (0..3).any(|i| (p[i] as i32 - q[i] as i32).abs() > tol))
        .count()
}

fn mean_luma(rgba: &[u8]) -> f32 {
    rgba.chunks_exact(4)
        .map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
        .sum::<f32>()
        / (rgba.len() / 4) as f32
}

fn near_color(rgba: &[u8], c: [f32; 4], tol: i32) -> usize {
    let t = [c[0] * 255.0, c[1] * 255.0, c[2] * 255.0];
    rgba.chunks_exact(4)
        .filter(|p| (0..3).all(|i| (p[i] as f32 - t[i]).abs() <= tol as f32))
        .count()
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

// ------------------------------------------------------------------ external device

fn external_device() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: std::env::var("RTLV_GPU").is_err(),
        compatible_surface: None,
    }));
    let Some(adapter) = adapter else {
        eprintln!("SKIPPED: no wgpu adapter available");
        return None;
    };
    // Same style of request an egui-wgpu host makes (default limits, no features).
    let (d, q) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .ok()?;
    Some((Arc::new(d), Arc::new(q)))
}

fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    w: u32,
    h: u32,
) -> Vec<u8> {
    let bpr = (w * 4).div_ceil(256) * 256;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (bpr * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv().unwrap().unwrap();
    let data = buf.slice(..).get_mapped_range();
    let mut out = Vec::new();
    for row in 0..h as usize {
        out.extend_from_slice(&data[row * bpr as usize..][..(w * 4) as usize]);
    }
    out
}

#[test]
fn render_to_works_with_an_externally_created_device() {
    let Some((device, queue)) = external_device() else {
        return;
    };
    let (w, h) = (320u32, 180u32);
    let scene = demo::build(&DemoConfig::small());
    let cam = Camera::new(&scene, [w as f32, h as f32]);
    let theme = Theme::dark();
    let mut reference: Option<Vec<u8>> = None;
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let mut r = Renderer::with_device(device.clone(), queue.clone(), format);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        r.render_to(&view, (w, h), &scene, &cam, &theme).unwrap();
        let mut img = read_texture(&device, &queue, &tex, w, h);
        if format == wgpu::TextureFormat::Bgra8Unorm {
            for p in img.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
        }
        let bg = theme.bg.map(|c| (c * 255.0).round() as i32);
        for i in 0..3 {
            assert!((img[i] as i32 - bg[i]).abs() <= 2, "{format:?} corner {i}");
        }
        assert!(r.stats().draw_calls > 0 && r.stats().visible_prims > 0);
        assert!(r.stats().cpu_ms >= 0.0);
        // Pick works on the externally driven renderer (sizes come from render_to).
        let centre = r.pick(w as f32 / 2.0, h as f32 / 2.0);
        assert!(centre.is_some(), "{format:?}: something under the centre");
        // sRGB and non-sRGB targets show the same picture (within quantisation).
        match &reference {
            None => reference = Some(img),
            Some(r0) => {
                if format.is_srgb() {
                    // Blending happens in linear space on sRGB targets: same picture, not same bits.
                    let (m0, m1) = (mean_luma(r0), mean_luma(&img));
                    assert!((m0 - m1).abs() < 20.0, "{format:?}: mean luma {m1} vs {m0}");
                } else {
                    assert_eq!(diff_pixels(r0, &img, 1), 0, "{format:?} equals Rgba8Unorm");
                }
            }
        }
    }
}

#[test]
fn prepare_paint_in_a_host_render_pass() {
    let Some((device, queue)) = external_device() else {
        return;
    };
    let (w, h) = (256u32, 144u32);
    let fmt = wgpu::TextureFormat::Rgba8Unorm;
    let scene = demo::build(&DemoConfig::small());
    let cam = Camera::new(&scene, [w as f32, h as f32]);
    let mut r = Renderer::with_device(device.clone(), queue.clone(), fmt);
    r.prepare((w, h), &scene, &cam, &Theme::dark());
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        r.paint(&mut pass);
    }
    queue.submit([enc.finish()]);
    let img = read_texture(&device, &queue, &tex, w, h);
    assert!(
        near_color(&img, [0.0, 0.0, 0.0, 1.0], 0) < (w * h) as usize,
        "scene was painted over the host clear"
    );
}

// ------------------------------------------------------------------ async pick

#[test]
fn async_pick_equals_sync_pick_on_a_grid() {
    let Some(mut r) = headless(480, 270) else {
        return;
    };
    let scene = demo::build(&DemoConfig::standard());
    let mut cam = Camera::new(&scene, [480.0, 270.0]);
    dive_l2(&scene, &mut cam);
    r.options = FrameOptions {
        forced_lod: Some(Lod::Near),
        ..Default::default()
    };
    r.render(&scene, &cam, &Theme::dark()).unwrap();
    let mut pts = Vec::new();
    for gy in 0..4 {
        for gx in 0..6 {
            pts.push((gx as f32 * 80.0 + 47.5, gy as f32 * 65.0 + 41.5));
        }
    }
    // Fire all requests first (none of them blocks), then collect.
    let mut handles: Vec<_> = pts.iter().map(|&(x, y)| r.pick_async(x, y)).collect();
    let mut got: Vec<Option<Option<Id>>> = vec![None; pts.len()];
    let t0 = std::time::Instant::now();
    while got.iter().any(|g| g.is_none()) {
        for (i, h) in handles.iter_mut().enumerate() {
            if got[i].is_none() {
                got[i] = h.try_get();
            }
        }
        assert!(t0.elapsed().as_secs() < 60, "async picks never completed");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut hits = 0;
    for (i, &(x, y)) in pts.iter().enumerate() {
        let sync = r.pick(x, y);
        assert_eq!(got[i].unwrap(), sync, "pixel ({x}, {y})");
        hits += sync.is_some() as usize;
    }
    assert!(hits >= 8, "grid hits {hits}");
    // Out of bounds resolves immediately to None; Future impl resolves too.
    let mut oob = r.pick_async(-3.0, 4.0);
    assert_eq!(oob.try_get(), Some(None));
    let fut = r.pick_async(240.0, 135.0);
    let via_future = pollster::block_on(fut);
    assert_eq!(via_future, r.pick(240.0, 135.0));
}

// ------------------------------------------------------------------ camera-relative precision

/// Integer-coordinate box grid around `(ox, oy)` (exactly representable in f32 up to 1.6e7).
fn grid_scene(ox: f32, oy: f32, origin: [f64; 2]) -> Scene {
    let mut s = Scene::new();
    s.origin = origin;
    let top = s.add_module("top", None, 0, [ox, oy, 1000.0, 600.0]);
    let root = s.add_module("root", Some(top), 1, [ox, oy, 1000.0, 600.0]);
    s.push_rect(RectInst {
        rect: [ox, oy, 1000.0, 600.0],
        radius: 8.0,
        layer: 1.0,
        kind: kind::BOX as f32,
        id: s.modules[root].id.0,
        owner: top as u32,
        ..Default::default()
    });
    for i in 0..3 {
        for j in 0..2 {
            let r = [
                ox + 50.0 + 310.0 * i as f32,
                oy + 60.0 + 280.0 * j as f32,
                250.0,
                200.0,
            ];
            let m = s.add_module(&format!("b{i}{j}"), Some(root), 2, r);
            s.push_rect(RectInst {
                rect: r,
                radius: 6.0,
                layer: 2.0,
                kind: kind::BOX as f32,
                id: s.modules[m].id.0,
                owner: root as u32,
                ..Default::default()
            });
            let eid = s.new_item(ItemKind::Edge, "w", root).0;
            s.push_edge(EdgeInst {
                p: [r[0] + 250.0, r[1] + 100.0, r[0] + 310.0, r[1] + 100.0],
                width: 3.0,
                layer: 2.0,
                kind: kind::SIGNAL_EDGE as f32,
                id: eid,
                owner: root as u32,
                ..Default::default()
            });
        }
    }
    s.finish();
    s
}

#[test]
fn camera_relative_rendering_is_stable_at_1e7_offsets() {
    let Some(mut r) = headless(640, 360) else {
        return;
    };
    let theme = Theme::dark();
    r.set_transitions_enabled(false);
    // the dot grid is anchored to absolute world coordinates, so it differs between offsets
    r.options = FrameOptions {
        forced_lod: Some(Lod::Mid),
        hide_grid: true,
        ..Default::default()
    };
    let mut images = Vec::new();
    for off in [0.0f32, 1.0e7, 1.6e7] {
        let scene = grid_scene(off, off, [0.0, 0.0]);
        let cam = Camera::new(&scene, [640.0, 360.0]);
        assert_eq!(cam.target, Vec2::new(off + 500.0, off + 300.0));
        r.render(&scene, &cam, &theme).unwrap();
        let img = r.read_rgba().unwrap();
        // Picking at the centre of the middle box still resolves it.
        let m = scene.modules[scene.root()].children[2];
        let rc = scene.modules[m].rect;
        let p = cam.project(Vec2::new(rc[0] + 100.0, rc[1] + 150.0));
        assert_eq!(r.pick(p.x, p.y), Some(scene.modules[m].id), "offset {off}");
        images.push(img);
    }
    for (i, img) in images.iter().enumerate().skip(1) {
        let bad = diff_pixels(&images[0], img, 3);
        assert!(
            bad < 40,
            "offset #{i}: {bad} pixels differ from the origin render (jitter)"
        );
    }
    save_png("precision-1e7", 640, 360, &images[1]);
}

#[test]
fn f64_origin_reconciles_scene_and_camera() {
    let Some(mut r) = headless(640, 360) else {
        return;
    };
    let theme = Theme::dark();
    r.set_transitions_enabled(false);
    r.options.hide_grid = true;
    let base = grid_scene(0.0, 0.0, [0.0, 0.0]);
    let cam0 = Camera::new(&base, [640.0, 360.0]);
    r.render(&base, &cam0, &theme).unwrap();
    let img0 = r.read_rgba().unwrap();
    // Same content declared 3e7 units away via the f64 origin; the camera follows via rebase.
    let far = grid_scene(0.0, 0.0, [3.0e7, -4.0e7]);
    let mut cam = Camera::new(&far, [640.0, 360.0]);
    assert_eq!(cam.origin, [3.0e7, -4.0e7]);
    r.render(&far, &cam, &theme).unwrap();
    assert_eq!(diff_pixels(&img0, &r.read_rgba().unwrap(), 0), 0);
    cam.rebase([3.0e7 - 1234.0, -4.0e7 + 77.0]);
    assert!(
        cam.target.x > 1000.0,
        "target is expressed relative to the new origin"
    );
    r.render(&far, &cam, &theme).unwrap();
    assert_eq!(
        diff_pixels(&img0, &r.read_rgba().unwrap(), 0),
        0,
        "renderer reconciles origins in f64"
    );
}

// ------------------------------------------------------------------ highlight / hover / select

#[test]
fn hover_select_and_highlight_paths_render_distinctly() {
    let Some(mut r) = headless(960, 540) else {
        return;
    };
    let scene = demo::build(&DemoConfig::standard());
    let mut cam = Camera::new(&scene, [960.0, 540.0]);
    let l2 = dive_l2(&scene, &mut cam);
    let theme = Theme::dark();
    r.set_transitions_enabled(false); // hover / select reach full intensity at once
    r.options = FrameOptions {
        forced_lod: Some(Lod::Near),
        ..Default::default()
    };
    let kids = &scene.modules[l2].children;
    let (a, b, c) = (
        scene.modules[kids[1]].id,
        scene.modules[kids[2]].id,
        scene.modules[kids[3]].id,
    );
    let wires: Vec<Id> = scene
        .edges
        .iter()
        .filter(|e| e.owner as usize == l2 && e.kind as u32 == kind::SIGNAL_EDGE)
        .map(|e| Id(e.id))
        .take(40)
        .collect();
    let shot = |r: &mut Renderer, name: &str| {
        r.render(&scene, &cam, &theme).unwrap();
        let img = r.read_rgba().unwrap();
        save_png(name, 960, 540, &img);
        img
    };
    let base = shot(&mut r, "t5-base");
    r.set_hover(Some(a));
    let hover = shot(&mut r, "t5-hover");
    r.set_hover(None);
    r.select(Some(b));
    let select = shot(&mut r, "t5-select");
    r.select(None);
    let mut set: HashSet<Id> = wires.iter().copied().collect();
    set.insert(c);
    r.set_highlight(&set);
    let hl = shot(&mut r, "t5-highlight");
    assert_eq!(r.highlight().len(), set.len());

    assert!(diff_pixels(&base, &hover, 4) > 200, "hover changes pixels");
    assert!(
        diff_pixels(&base, &select, 4) > 200,
        "select changes pixels"
    );
    assert!(diff_pixels(&base, &hl, 4) > 200, "highlight changes pixels");
    assert!(diff_pixels(&hover, &select, 4) > 200);
    assert!(diff_pixels(&select, &hl, 4) > 200);
    // The highlight colour only appears when a set is active; select/hover colours are different.
    let tol = 40;
    assert!(
        near_color(&hl, theme.highlight, tol) > 150,
        "glow in highlight colour"
    );
    assert_eq!(near_color(&base, theme.highlight, tol), 0);
    assert_eq!(near_color(&select, theme.highlight, tol), 0);
    assert!(near_color(&select, theme.select, tol) > 150);
    assert!(near_color(&hover, theme.hover, 20) > 100);
    // Clearing the set restores the base picture exactly.
    r.set_highlight(&HashSet::new());
    let again = shot(&mut r, "t5-base-again");
    assert_eq!(diff_pixels(&base, &again, 0), 0);
    // Light theme too (soft shadow instead of glow, colour still distinct).
    let light = Theme::light();
    r.set_highlight(&set);
    r.render(&scene, &cam, &light).unwrap();
    let img = r.read_rgba().unwrap();
    save_png("t5-highlight-light", 960, 540, &img);
    assert!(near_color(&img, light.highlight, 40) > 100);
}

// ------------------------------------------------------------------ scene morph

#[test]
fn scene_swap_morphs_between_endpoints_without_popping() {
    let Some(mut r) = headless(640, 360) else {
        return;
    };
    let theme = Theme::dark();
    let a = demo::build(&DemoConfig::small());
    let mut b = a.clone();
    // Same ids, one box moves and grows (like a relayout after expand/collapse).
    let target = b.modules[b.root()].children[0];
    let tid = b.modules[target].id.0;
    for rc in b.rects.iter_mut().filter(|rc| rc.id == tid) {
        rc.rect[0] += 60.0;
        rc.rect[2] *= 1.3;
    }
    b.finish();
    assert_ne!(a.generation, b.generation);
    let cam = Camera::new(&a, [640.0, 360.0]);

    r.render(&a, &cam, &theme).unwrap();
    let img_a = r.read_rgba().unwrap();
    assert!(!r.is_animating());

    // Fresh renderer, no transition: the settled picture of b.
    let mut r2 = headless(640, 360).unwrap();
    r2.render(&b, &cam, &theme).unwrap();
    let img_b = r2.read_rgba().unwrap();
    assert!(
        diff_pixels(&img_a, &img_b, 4) > 100,
        "scenes differ visibly"
    );

    r.set_transition_progress(Some(0.0));
    r.render(&b, &cam, &theme).unwrap();
    assert!(r.is_animating());
    let at0 = r.read_rgba().unwrap();
    assert_eq!(
        diff_pixels(&at0, &img_a, 1),
        0,
        "t=0 shows the old scene exactly"
    );

    // Sweep: successive frames differ by a bounded amount (no popping) and move monotonically
    // from a towards b.
    let mut prev = at0.clone();
    let mut dist_a = Vec::new();
    for i in 1..=12 {
        r.set_transition_progress(Some(i as f32 / 13.0));
        r.render(&b, &cam, &theme).unwrap();
        let img = r.read_rgba().unwrap();
        let step = diff_pixels(&prev, &img, 8);
        assert!(
            step < 640 * 360 / 12,
            "frame {i}: {step} pixels changed at once"
        );
        dist_a.push(diff_pixels(&img_a, &img, 4));
        if i == 6 {
            save_png("t5-morph-mid", 640, 360, &img);
        }
        prev = img;
    }
    assert!(
        dist_a[5] > 0 && dist_a.last().unwrap() > &dist_a[0],
        "{dist_a:?}"
    );
    // Progress 1 finishes the transition and equals the direct render of b.
    r.set_transition_progress(Some(1.0));
    r.render(&b, &cam, &theme).unwrap();
    assert!(!r.is_animating());
    assert_eq!(diff_pixels(&r.read_rgba().unwrap(), &img_b, 1), 0);

    // Transitions can be disabled: swap shows b immediately.
    r.set_transition_progress(None);
    r.set_transitions_enabled(false);
    r.render(&a, &cam, &theme).unwrap();
    r.render(&b, &cam, &theme).unwrap();
    assert!(!r.is_animating());
    assert_eq!(diff_pixels(&r.read_rgba().unwrap(), &img_b, 1), 0);
}

#[test]
fn wall_clock_transition_finishes_within_200ms() {
    let Some(mut r) = headless(320, 180) else {
        return;
    };
    let theme = Theme::dark();
    let a = demo::build(&DemoConfig::small());
    let mut b = a.clone();
    b.finish();
    let cam = Camera::new(&a, [320.0, 180.0]);
    r.render(&a, &cam, &theme).unwrap();
    r.render(&b, &cam, &theme).unwrap();
    assert!(r.is_animating());
    std::thread::sleep(std::time::Duration::from_millis(220));
    r.render(&b, &cam, &theme).unwrap();
    assert!(!r.is_animating());
    const { assert!(rtlv_render::morph::DURATION <= 0.2) };
}

#[test]
fn text_run_with_lowercase_renders_ink() {
    // Lowercase / punctuation names (RTL is case sensitive) render as ink, not blanks.
    let Some(mut r) = headless(400, 120) else {
        return;
    };
    let mut s = Scene::new();
    let top = s.add_module("top", None, 0, [0.0, 0.0, 400.0, 120.0]);
    let root = s.add_module("root", Some(top), 1, [0.0, 0.0, 400.0, 120.0]);
    s.add_module("child", Some(root), 2, [200.0, 80.0, 20.0, 20.0]);
    s.push_text(TextRun {
        text: "u_dec[3:0].qSel".into(),
        pos: [10.0, 50.0],
        size: 52.0,
        layer: 2,
        owner: root as u32,
        ..Default::default()
    });
    s.finish();
    let cam = Camera::new(&s, [400.0, 120.0]);
    let theme = Theme::dark();
    r.render(&s, &cam, &theme).unwrap();
    let img = r.read_rgba().unwrap();
    save_png("t5-text", 400, 120, &img);
    assert!(near_color(&img, theme.text, 30) > 250, "glyph ink present");
}

// ------------------------------------------------------------------ motion settles

#[test]
fn hover_and_flow_animate_only_while_needed() {
    let Some(mut r) = headless(320, 180) else {
        return;
    };
    let scene = demo::build(&DemoConfig::small());
    let cam = Camera::new(&scene, [320.0, 180.0]);
    let theme = Theme::dark();
    r.render(&scene, &cam, &theme).unwrap();
    assert!(!r.is_animating(), "an idle scene asks for no repaint");
    assert!(!cam.is_animating());
    let id = scene.modules[scene.root()].id;
    r.set_hover(Some(id));
    r.select(Some(id));
    assert!(r.is_animating(), "state not drawn yet");
    std::thread::sleep(std::time::Duration::from_millis(180));
    r.render(&scene, &cam, &theme).unwrap();
    assert!(!r.is_animating(), "fade finished");
    r.set_hover(Some(id));
    assert!(!r.is_animating(), "unchanged hover is not a change");
    // wire flow runs only on a highlight, and only when asked for
    let set: HashSet<Id> = [Id(scene.edges[0].id)].into();
    r.set_highlight(&set);
    r.render(&scene, &cam, &theme).unwrap();
    assert!(!r.is_animating());
    r.set_flow(true);
    r.render(&scene, &cam, &theme).unwrap();
    assert!(r.is_animating());
    r.set_highlight(&HashSet::new());
    r.render(&scene, &cam, &theme).unwrap();
    assert!(!r.is_animating());
}

/// A parent with one keyed box and the keyed scene behind it.
fn linked_pair() -> (Scene, Scene) {
    let mk = |key: u64, boxes: &[(u64, [f32; 4])]| {
        let mut s = Scene::new();
        let top = s.add_module("", None, 0, [0.0, 0.0, 800.0, 450.0]);
        let root = s.add_module("r", Some(top), 1, [0.0, 0.0, 800.0, 450.0]);
        s.set_key(s.modules[root].id, key);
        for &(k, rect) in boxes {
            let m = s.add_module("b", Some(root), 2, rect);
            s.set_key(s.modules[m].id, k);
            s.push_rect(RectInst {
                rect,
                radius: 10.0,
                layer: 2.0,
                kind: kind::BOX as f32,
                accent: (k % 7) as f32,
                id: s.modules[m].id.0,
                owner: root as u32,
                ..Default::default()
            });
        }
        s.finish();
        s
    };
    (
        mk(1, &[(2, [500.0, 150.0, 200.0, 120.0])]),
        mk(
            2,
            &[
                (3, [80.0, 80.0, 220.0, 140.0]),
                (4, [480.0, 200.0, 220.0, 140.0]),
            ],
        ),
    )
}

#[test]
fn dive_hand_over_starts_at_the_old_picture_and_settles() {
    let Some(mut r) = headless(640, 360) else {
        return;
    };
    r.options.hide_grid = true;
    let theme = Theme::dark();
    let (parent, child) = linked_pair();
    let mut cam = Camera::new(&parent, [640.0, 360.0]);
    r.render(&parent, &cam, &theme).unwrap();
    let before = r.read_rgba().unwrap();
    cam.transition(&parent, &child);
    r.render(&child, &cam, &theme).unwrap();
    assert!(r.is_animating() && cam.is_animating());
    let start = r.read_rgba().unwrap();
    assert!(
        diff_pixels(&before, &start, 3) < 200,
        "first frame of the dive shows the parent where it was: {}",
        diff_pixels(&before, &start, 3)
    );
    let mut frames = 0;
    while cam.is_animating() {
        cam.update(1.0 / 60.0);
        r.render(&child, &cam, &theme).unwrap();
        frames += 1;
        assert!(frames < 120);
    }
    assert!(frames >= 12, "animated over {frames} frames");
    assert!(!r.is_animating());
    let end = r.read_rgba().unwrap();
    let mut fresh = headless(640, 360).unwrap();
    fresh.options.hide_grid = true;
    fresh.render(&child, &cam, &theme).unwrap();
    assert_eq!(diff_pixels(&end, &fresh.read_rgba().unwrap(), 1), 0);
}
