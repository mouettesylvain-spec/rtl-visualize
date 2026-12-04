//! T24 headless tests: the unconnected markers differ in shape and colour in both themes, a
//! partial one is hollow, warnings survive zooming far out and every marker picks as its item.
//! Each test skips (with a message) when no wgpu adapter is available.

use glam::Vec2;
use rtlv_render::lod::kind;
use rtlv_render::scene::{ItemKind, RectInst, style};
use rtlv_render::{Camera, FrameOptions, Id, Lod, Renderer, Scene, Theme};

const W: u32 = 480;
const H: u32 = 270;

fn headless() -> Option<Renderer> {
    match Renderer::new_headless(W, H, std::env::var("RTLV_GPU").is_err()) {
        Ok(mut r) => {
            r.set_transitions_enabled(false);
            Some(r)
        }
        Err(e) => {
            eprintln!("SKIPPED: no wgpu adapter available ({e})");
            None
        }
    }
}

/// Four markers in a row: warning full / partial, quiet full / partial.
const MARKS: [(u32, u32, f32, f32); 4] = [
    (style::WARN_MARK, kind::BOX, 0.0, 90.0),
    (style::WARN_MARK, kind::BOX, 1.0, 190.0),
    (style::DIM_MARK, kind::PORT, 0.0, 290.0),
    (style::DIM_MARK, kind::PORT, 1.0, 390.0),
];
const SIDE: f32 = 40.0;
const Y: f32 = 135.0;

fn scene(marks: bool) -> (Scene, Vec<Id>) {
    let mut s = Scene::new();
    let rect = [0.0, 0.0, W as f32, H as f32];
    let top = s.add_module("top", None, 0, rect);
    let root = s.add_module("r", Some(top), 1, rect);
    let mut ids = Vec::new();
    for (st, k, param, x) in MARKS {
        let id = s.new_item(ItemKind::Port, "p", root);
        ids.push(id);
        if marks {
            s.push_rect(RectInst {
                rect: [x - SIDE * 0.5, Y - SIDE * 0.5, SIDE, SIDE],
                layer: 2.0,
                kind: k as f32,
                id: id.0,
                owner: root as u32,
                style: st,
                param,
                ..Default::default()
            });
        }
    }
    s.finish();
    (s, ids)
}

fn camera(s: &Scene, zoom: f32) -> Camera {
    let mut c = Camera::new(s, [W as f32, H as f32]);
    c.target = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    c.zoom = zoom;
    c
}

fn shot(r: &mut Renderer, s: &Scene, cam: &Camera, theme: &Theme) -> Vec<u8> {
    r.render(s, cam, theme).unwrap();
    r.read_rgba().unwrap()
}

/// Pixels around the projected marker centre that differ from the empty scene.
fn inked(img: &[u8], base: &[u8], at: Vec2, half: i32) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    for dy in -half..=half {
        for dx in -half..=half {
            let (x, y) = (at.x as i32 + dx, at.y as i32 + dy);
            if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
                continue;
            }
            let i = ((y as u32 * W + x as u32) * 4) as usize;
            if (0..3).any(|k| img[i + k].abs_diff(base[i + k]) > 24) {
                out.push([img[i], img[i + 1], img[i + 2]]);
            }
        }
    }
    out
}

fn near(p: [u8; 3], c: [f32; 4]) -> bool {
    (0..3).all(|k| (p[k] as f32 - c[k] * 255.0).abs() < 20.0)
}

#[test]
fn markers_differ_by_shape_colour_and_fill_in_both_themes() {
    let Some(mut r) = headless() else { return };
    let (s, ids) = scene(true);
    let (empty, _) = scene(false);
    let cam = camera(&s, 1.0);
    r.options = FrameOptions {
        forced_lod: Some(Lod::Near),
        hide_grid: true,
        ..Default::default()
    };
    for theme in [Theme::dark(), Theme::light()] {
        let base = shot(&mut r, &empty, &cam, &theme);
        let img = shot(&mut r, &s, &cam, &theme);
        let count: Vec<(usize, usize, usize)> = MARKS
            .iter()
            .map(|m| {
                let px = inked(&img, &base, cam.project(Vec2::new(m.3, Y)), 22);
                let warn = px.iter().filter(|p| near(**p, theme.warn_marker())).count();
                let dim = px.iter().filter(|p| near(**p, theme.dim_marker())).count();
                (px.len(), warn, dim)
            })
            .collect();
        let [full, part, quiet, hollow] = count[..] else {
            unreachable!()
        };
        // colour
        assert!(full.1 > 300 && full.2 == 0, "{} {count:?}", theme.name);
        assert!(quiet.2 > 400 && quiet.1 == 0, "{} {count:?}", theme.name);
        // hollow: clearly less ink than filled
        assert!(part.1 > 100 && part.1 * 5 < full.1 * 4, "{count:?}");
        assert!(hollow.2 > 100 && hollow.2 * 4 < quiet.2 * 3, "{count:?}");
        // shape: a triangle is wide at the bottom and thin at the top, a diamond is symmetric
        let rows = |x: f32, dy: f32, c: [f32; 4]| {
            inked(&img, &base, cam.project(Vec2::new(x, Y + dy)), 3)
                .iter()
                .filter(|p| near(**p, c))
                .count()
        };
        let w = theme.warn_marker();
        assert!(rows(MARKS[0].3 - 10.0, 13.0, w) > rows(MARKS[0].3 - 10.0, -13.0, w) + 20);
        let d = theme.dim_marker();
        assert_eq!(rows(MARKS[2].3 - 14.0, 14.0, d), 0);
        assert_eq!(rows(MARKS[2].3 - 14.0, -14.0, d), 0);
    }
    for (m, id) in MARKS.iter().zip(&ids) {
        let p = cam.project(Vec2::new(m.3, Y + 5.0));
        assert_eq!(r.pick(p.x, p.y), Some(*id));
    }
}

#[test]
fn warnings_stay_visible_far_out_and_quiet_markers_leave_with_the_ports() {
    let Some(mut r) = headless() else { return };
    let (s, _) = scene(true);
    let (empty, _) = scene(false);
    r.options = FrameOptions {
        forced_lod: Some(Lod::Far),
        hide_grid: true,
        ..Default::default()
    };
    // at 8 % a 40 unit marker would be 3 px: warnings are drawn larger than their world size
    let cam = camera(&s, 0.08);
    let theme = Theme::dark();
    let base = shot(&mut r, &empty, &cam, &theme);
    let img = shot(&mut r, &s, &cam, &theme);
    let warn = inked(&img, &base, cam.project(Vec2::new(MARKS[0].3, Y)), 3);
    assert!(
        warn.iter()
            .filter(|p| near(**p, theme.warn_marker()))
            .count()
            >= 5,
        "{warn:?}"
    );
    let quiet = inked(&img, &base, cam.project(Vec2::new(MARKS[2].3, Y)), 3);
    assert!(quiet.is_empty(), "{quiet:?}");
}
