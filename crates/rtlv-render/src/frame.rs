//! Per-frame CPU pass: turns camera + scene into the per-container parameter table the shaders read
//! (layer alpha and LOD weights), plus visibility bookkeeping (visible layers, primitive count).

use crate::camera::Camera;
use crate::lod::{self, Lod, kind};
use crate::scene::Scene;

#[derive(Clone, Debug, Default)]
pub struct FrameOptions {
    /// Forces a LOD for every container (keys 1/2/3).
    pub forced_lod: Option<Lod>,
    /// Stress mode: every container in view shows its interior (ghost ramp disabled).
    pub show_all: bool,
    /// Text drawn in the top-left corner.
    pub hud: String,
    /// Suppresses the background dot grid.
    pub hide_grid: bool,
}

#[derive(Clone, Debug)]
pub struct FrameParams {
    /// One `(layer_alpha, port, bundle, edge)` vector per module (as container).
    pub params: Vec<[f32; 4]>,
    /// Indexed by layer: does anything on that layer need drawing?
    pub layer_visible: Vec<bool>,
    /// Instances with non-negligible weight inside the viewport.
    pub visible_primitives: u64,
    /// LOD class of the focus container.
    pub focus_lod: Lod,
}

/// Opacity of the container on the path root..focus as a function of `k = children_layer - front`.
pub fn back_alpha(k: f32) -> f32 {
    if k >= 0.0 {
        1.0
    } else if k >= -1.0 {
        1.0 + k * 0.6
    } else if k >= -2.0 {
        0.4 + (k + 1.0) * 0.28
    } else if k >= -3.0 {
        0.12 + (k + 2.0) * 0.12
    } else {
        0.0
    }
}

/// Interior visibility of a container that is not on the focus path, from its on-screen width.
pub fn ghost_ramp(px: f32) -> f32 {
    let t = ((px - 250.0) / 250.0).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn intersects(r: [f32; 4], bb: [f32; 4]) -> bool {
    r[0] <= bb[2] && r[0] + r[2] >= bb[0] && r[1] <= bb[3] && r[1] + r[3] >= bb[1]
}

pub fn compute(scene: &Scene, cam: &Camera, opts: &FrameOptions) -> FrameParams {
    let n = scene.modules.len();
    let f = cam.front_layer();
    let focus = cam.focus();
    let path = cam.focus_path();
    let bb = cam.visible_aabb(0.25);
    let logical = cam.zoom / cam.pixels_per_point();
    let mut alpha = vec![0.0f32; n];
    let mut params = vec![[0.0f32; 4]; n];
    let mut layer_visible = vec![false; scene.max_layer as usize + 2];
    let mut visible = 0u64;
    let forced = opts
        .forced_lod
        .or(if opts.show_all { Some(Lod::Near) } else { None });
    for (i, m) in scene.modules.iter().enumerate() {
        if m.children.is_empty() && m.layer_mask == 0 {
            continue;
        }
        let child_layer = m.layer as f32 + 1.0;
        let on_path = i == 0 || path.contains(&i);
        let mut a = if on_path {
            back_alpha(child_layer - f)
        } else {
            let parent = m.parent.map_or(1.0, |p| alpha[p]);
            parent
                * if opts.show_all {
                    1.0
                } else {
                    ghost_ramp(m.rect[2] * logical)
                }
        };
        if !on_path && !intersects(m.rect, bb) {
            a = 0.0;
        }
        if a < 0.01 {
            a = 0.0;
        }
        alpha[i] = a;
        if a == 0.0 {
            continue;
        }
        let w = lod::weights(m.child_w * logical, forced);
        let p = [a, w.port, w.bundle, w.edge];
        params[i] = p;
        let mut any = false;
        for k in 0..kind::COUNT {
            if lod::kind_weight(k as u32, p) > 0.01 && m.counts[k] > 0 {
                visible += m.counts[k] as u64;
                any = true;
            }
        }
        if any {
            for (l, v) in layer_visible.iter_mut().enumerate().take(64) {
                *v |= m.layer_mask & (1 << l) != 0;
            }
        }
    }
    let fm = &scene.modules[focus];
    FrameParams {
        params,
        layer_visible,
        visible_primitives: visible,
        focus_lod: Lod::classify(fm.child_w * logical),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use glam::Vec2;

    #[test]
    fn back_alpha_is_continuous_monotonic() {
        let mut prev = back_alpha(-5.0);
        let mut k = -5.0;
        while k < 1.0 {
            k += 0.01;
            let a = back_alpha(k);
            assert!(a + 1e-6 >= prev && (a - prev).abs() < 0.02);
            prev = a;
        }
        assert_eq!(back_alpha(0.0), 1.0);
        assert!((back_alpha(-1.0) - 0.4).abs() < 1e-6);
        assert_eq!(back_alpha(-3.0), 0.0);
    }

    #[test]
    fn initial_view_shows_root_children_at_far_lod() {
        let s = demo::build(&demo::DemoConfig::standard());
        let c = Camera::new(&s, [320.0, 180.0]);
        let fp = compute(&s, &c, &FrameOptions::default());
        assert_eq!(fp.params[s.root()][0], 1.0);
        assert!(
            fp.params[0][0] > 0.3 && fp.params[0][0] < 0.5,
            "root box as translucent context"
        );
        assert!(fp.visible_primitives > 0);
        assert_eq!(fp.focus_lod, Lod::Far);
        let child = s.modules[s.root()].children[0];
        assert_eq!(
            fp.params[child][0], 0.0,
            "grandchildren hidden until zoomed"
        );
    }

    #[test]
    fn forced_lod_changes_visible_count() {
        let s = demo::build(&demo::DemoConfig::small());
        let c = Camera::new(&s, [1280.0, 720.0]);
        let far = compute(
            &s,
            &c,
            &FrameOptions {
                forced_lod: Some(Lod::Far),
                ..Default::default()
            },
        );
        let near = compute(
            &s,
            &c,
            &FrameOptions {
                forced_lod: Some(Lod::Near),
                ..Default::default()
            },
        );
        assert!(near.visible_primitives > far.visible_primitives);
    }

    #[test]
    fn dive_animation_never_pops() {
        let s = demo::build(&demo::DemoConfig::small());
        let mut c = Camera::new(&s, [1280.0, 720.0]);
        let child = s.modules[s.root()].children[0];
        c.dive_to(&s, s.modules[child].id);
        let opts = FrameOptions::default();
        let mut prev = compute(&s, &c, &opts);
        let mut steps = 0;
        while c.is_animating() {
            c.update(1.0 / 240.0);
            steps += 1;
            let cur = compute(&s, &c, &opts);
            let vis = c.visible_aabb(0.0);
            for i in 0..prev.params.len() {
                let r = s.modules[i].rect;
                if r[0] > vis[2] || r[0] + r[2] < vis[0] || r[1] > vis[3] || r[1] + r[3] < vis[1] {
                    continue;
                }
                let d = (cur.params[i][0] - prev.params[i][0]).abs();
                assert!(d < 0.12, "module {i} alpha jumped {d} at step {steps}");
            }
            prev = cur;
        }
        assert!(steps >= 48, "at least 200 ms at 240 Hz");
        // After the dive the previous layer is context (translucent) and the new one is in front.
        assert!((prev.params[c.focus()][0] - 1.0).abs() < 1e-6);
        assert!(prev.params[s.root()][0] < 0.5);
    }

    #[test]
    fn show_all_exposes_every_visible_container() {
        let s = demo::build(&demo::DemoConfig::small());
        let mut c = Camera::new(&s, [1280.0, 720.0]);
        c.target = Vec2::new(
            s.modules[s.root()].rect[0] + 100.0,
            s.modules[s.root()].rect[1] + 100.0,
        );
        let all = compute(
            &s,
            &c,
            &FrameOptions {
                show_all: true,
                ..Default::default()
            },
        );
        let normal = compute(&s, &c, &FrameOptions::default());
        assert!(all.visible_primitives >= normal.visible_primitives);
    }
}
