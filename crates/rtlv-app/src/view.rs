//! The interactive view of the canvas: camera, input handling and motion. No GPU code here, so
//! the exact behaviour of the windowed canvas (resize, inertia, smooth zoom, scene flights, when
//! to repaint) is testable headless.

use std::sync::Arc;

use glam::Vec2;
use rtlv_render::camera::{DIVE_IN_FRAC, GO_UP_FRAC};
use rtlv_render::{Camera, Id, Transition};
use rtlv_scene::ModuleScene;

use crate::canvas::{CanvasCmd, CanvasEvent, ViewInfo};

/// Zoom factor of one zoom-button / keyboard step.
const ZOOM_STEP: f32 = 1.35;
/// Arrow-key glide speed in logical pixels per second.
const KEY_FLING: f32 = 1400.0;
/// A drag released after resting this long does not glide.
const REST_SECS: f64 = 0.09;
/// A zoom-driven dive that produced no new scene is forgotten after this long.
const ZOOM_NAV_TIMEOUT: f64 = 1.5;
/// A fly-to frames the box together with this much surrounding context (fraction per side).
const FLY_PAD: f32 = 0.75;

/// What identifies the picture on screen; picking and repaint decisions compare it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewKey {
    scene: usize,
    target: [u32; 2],
    zoom: u32,
    size: [u32; 2],
}

/// Decides when a hover pick is worth issuing: only after the pointer or the picture changed,
/// and only once the picture on screen is the one being asked about. A resting pointer over a
/// resting canvas therefore never causes another frame.
#[derive(Default, Debug)]
pub struct HoverGate {
    shown: Option<ViewKey>,
    asked: Option<([i32; 2], ViewKey)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Nothing to do; no frame needed.
    Idle,
    /// The picture just changed: draw one more frame, then ask.
    Settle,
    /// Issue a pick now.
    Pick,
}

impl HoverGate {
    pub fn step(&mut self, pointer: Option<[f32; 2]>, view: ViewKey, moving: bool) -> Gate {
        let settled = self.shown == Some(view);
        self.shown = Some(view);
        let Some(p) = pointer else {
            self.asked = None;
            return Gate::Idle;
        };
        if moving {
            return Gate::Idle; // the motion itself keeps frames coming
        }
        let want = ([p[0].round() as i32, p[1].round() as i32], view);
        if self.asked == Some(want) {
            return Gate::Idle;
        }
        if !settled {
            return Gate::Settle;
        }
        self.asked = Some(want);
        Gate::Pick
    }

    /// Ask again for the current position (the previous request was superseded).
    pub fn forget(&mut self) {
        self.asked = None;
    }
}

/// Camera and input state of one canvas.
#[derive(Default)]
pub struct View {
    scene: Option<Arc<ModuleScene>>,
    camera: Option<Camera>,
    size_px: [u32; 2],
    ppp: f32,
    /// The user has not moved the view since it was last fitted: a resize fits again.
    follow_fit: bool,
    pending_fly: Option<Id>,
    /// Sign of the wheel / pinch gesture still being applied (zoom-driven dive and up).
    zoom_dir: i8,
    zoom_cursor: Vec2,
    /// A dive/up was requested by zooming and the new scene has not arrived yet.
    nav_since: Option<f64>,
    last_move: f64,
}

fn rect_centre(r: [f32; 4]) -> Vec2 {
    Vec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
}

impl View {
    pub fn scene(&self) -> Option<&Arc<ModuleScene>> {
        self.scene.as_ref()
    }

    pub fn camera(&self) -> Option<&Camera> {
        self.camera.as_ref()
    }

    pub fn size_px(&self) -> [u32; 2] {
        self.size_px
    }

    pub fn is_animating(&self) -> bool {
        self.camera.as_ref().is_some_and(Camera::is_animating)
    }

    pub fn info(&self) -> Option<ViewInfo> {
        let c = self.camera.as_ref()?;
        Some(ViewInfo {
            viewport_px: [c.viewport.x, c.viewport.y],
            zoom: c.zoom / c.pixels_per_point(),
            target: c.target.into(),
            fit_zoom: self.scene.as_ref().map_or(0.0, |s| {
                let s = &s.render_scene;
                c.fit_zoom(s.modules[s.root()].rect) / c.pixels_per_point()
            }),
            animating: c.is_animating(),
            following_fit: self.follow_fit,
        })
    }

    pub fn key(&self) -> Option<ViewKey> {
        let c = self.camera.as_ref()?;
        let s = self.scene.as_ref()?;
        Some(ViewKey {
            scene: Arc::as_ptr(s) as usize,
            target: [c.target.x.to_bits(), c.target.y.to_bits()],
            zoom: c.zoom.to_bits(),
            size: self.size_px,
        })
    }

    /// A new focus scene: the camera flies there from the current view (dive / rise), stays put
    /// when only the layout of the same module changed, and fades in otherwise.
    pub fn set_scene(&mut self, scene: Arc<ModuleScene>) {
        let old = self.scene.replace(scene.clone());
        self.nav_since = None;
        self.zoom_dir = 0;
        self.pending_fly = None;
        let (Some(cam), Some(old)) = (self.camera.as_mut(), old) else {
            return;
        };
        match cam.transition(&old.render_scene, &scene.render_scene) {
            Transition::Dive | Transition::Rise => self.follow_fit = true,
            Transition::Jump => {
                cam.zoom *= 0.88;
                cam.fit(&scene.render_scene);
                self.follow_fit = true;
            }
            Transition::Reshape => {
                if self.follow_fit {
                    cam.fit(&scene.render_scene);
                }
            }
        }
    }

    pub fn fly_to(&mut self, id: Id) {
        let (Some(cam), Some(sc)) = (self.camera.as_mut(), self.scene.as_ref()) else {
            self.pending_fly = Some(id);
            return;
        };
        let rs = &sc.render_scene;
        let Some(m) = rs.module_of(id).filter(|m| *m != rs.root()) else {
            return;
        };
        let r = rs.modules[m].rect;
        let (px, py) = (r[2] * FLY_PAD, r[3] * FLY_PAD);
        cam.fit_rect([r[0] - px, r[1] - py, r[2] + 2.0 * px, r[3] + 2.0 * py]);
        self.follow_fit = false;
    }

    /// Follow the size of the area the canvas occupies (window resize, maximize, fullscreen,
    /// panels opening).
    pub fn resize(&mut self, size_px: [u32; 2], ppp: f32) {
        let Some(scene) = self.scene.clone() else {
            return;
        };
        let changed = self.size_px != size_px || self.ppp != ppp;
        self.size_px = size_px;
        self.ppp = ppp;
        let view = [size_px[0] as f32, size_px[1] as f32];
        match self.camera.as_mut() {
            None => {
                let mut cam = Camera::with_pixels_per_point(&scene.render_scene, view, ppp);
                // entrance: settle into the fitted view
                cam.zoom *= 0.9;
                cam.fit(&scene.render_scene);
                self.camera = Some(cam);
                self.follow_fit = true;
                if let Some(id) = self.pending_fly.take() {
                    self.fly_to(id);
                }
            }
            Some(cam) if changed => {
                cam.set_pixels_per_point(ppp);
                cam.resize(view[0], view[1]);
                if self.follow_fit {
                    if cam.is_animating() {
                        cam.fit(&scene.render_scene);
                    } else {
                        // nothing in flight: the picture tracks the window edge exactly
                        let mut fresh =
                            Camera::with_pixels_per_point(&scene.render_scene, view, ppp);
                        fresh.rebase(cam.origin);
                        *cam = fresh;
                    }
                }
            }
            Some(_) => {}
        }
    }

    pub fn command(&mut self, cmd: CanvasCmd) {
        let (Some(cam), Some(sc)) = (self.camera.as_mut(), self.scene.as_ref()) else {
            return;
        };
        let centre = cam.viewport * 0.5;
        let ppp = cam.pixels_per_point();
        match cmd {
            CanvasCmd::Fit => {
                cam.fit(&sc.render_scene);
                self.follow_fit = true;
                return;
            }
            CanvasCmd::ZoomIn => cam.zoom_smooth(centre, ZOOM_STEP),
            CanvasCmd::ZoomOut => cam.zoom_smooth(centre, 1.0 / ZOOM_STEP),
            CanvasCmd::ActualSize => cam.zoom_smooth(centre, ppp / cam.zoom),
            // the content moves against the arrow, as when scrolling a page
            CanvasCmd::Pan(x, y) => cam.fling(Vec2::new(-x, -y) * KEY_FLING * ppp),
        }
        self.follow_fit = false;
        self.zoom_dir = 0;
    }

    /// Apply this frame's pointer input to the canvas area `rect` and advance the motion.
    /// Requests repaints only while something is moving.
    pub fn interact(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        resp: &egui::Response,
    ) -> Vec<CanvasEvent> {
        let mut events = Vec::new();
        let ppp = ui.ctx().pixels_per_point();
        self.resize(
            [
                (rect.width() * ppp).round().max(1.0) as u32,
                (rect.height() * ppp).round().max(1.0) as u32,
            ],
            ppp,
        );
        let Some(scene) = self.scene.clone() else {
            return events;
        };
        let Some(cam) = self.camera.as_mut() else {
            return events;
        };
        let to_px = |p: egui::Pos2| Vec2::new((p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp);
        let (now, dt, scroll, pinch, pressed) = ui.input(|i| {
            (
                i.time,
                i.stable_dt.min(0.1),
                i.smooth_scroll_delta,
                i.zoom_delta(),
                i.pointer.any_pressed(),
            )
        });
        let flying = cam.scene_link().is_some();
        // pressing on a moving canvas catches it
        if pressed && resp.is_pointer_button_down_on() && cam.is_animating() && !flying {
            cam.stop();
        }
        if let Some(p) = resp.hover_pos() {
            let at = to_px(p);
            // wheel input during a flight between scenes would cut it short
            if !flying && self.nav_since.is_none() {
                let factor = pinch * (scroll.y * 0.0025).exp();
                if (factor - 1.0).abs() > 1e-4 {
                    cam.zoom_smooth(at, factor);
                    self.zoom_dir = if factor > 1.0 { 1 } else { -1 };
                    self.zoom_cursor = at;
                    self.follow_fit = false;
                }
                // horizontal trackpad scroll pans
                if scroll.x.abs() > 0.5 {
                    cam.target.x -= scroll.x * ppp / cam.zoom;
                    self.follow_fit = false;
                }
            }
        }
        if resp.drag_started() {
            cam.drag_start();
            self.last_move = now;
        }
        if resp.dragged() {
            let d = resp.drag_delta() * ppp;
            if d != egui::Vec2::ZERO {
                cam.drag(Vec2::new(d.x, d.y), dt);
                self.last_move = now;
                self.follow_fit = false;
                self.zoom_dir = 0;
            }
        }
        if resp.drag_stopped() {
            if now - self.last_move > REST_SECS {
                cam.stop();
            } else {
                cam.drag_end();
            }
        }
        cam.update(dt);

        // semantic zoom: wheeling far enough into a box dives, far enough out goes up
        if self.nav_since.is_some_and(|t| now - t > ZOOM_NAV_TIMEOUT) {
            self.nav_since = None;
        }
        if self.zoom_dir != 0 && self.nav_since.is_none() && cam.scene_link().is_none() {
            let rs = &scene.render_scene;
            let share = |r: [f32; 4]| {
                (r[2] * cam.zoom / cam.viewport.x).max(r[3] * cam.zoom / cam.viewport.y)
            };
            if self.zoom_dir > 0 {
                let p = cam.unproject(self.zoom_cursor);
                let hit = rs.modules[rs.root()].children.iter().find(|&&c| {
                    let r = rs.modules[c].rect;
                    let inside =
                        p.x >= r[0] && p.x <= r[0] + r[2] && p.y >= r[1] && p.y <= r[1] + r[3];
                    inside && share(r) >= DIVE_IN_FRAC
                });
                if let Some(&c) = hit {
                    events.push(CanvasEvent::ZoomInto(rs.modules[c].id));
                    self.nav_since = Some(now);
                    self.zoom_dir = 0;
                }
            } else {
                let r = rs.modules[rs.root()].rect;
                let centred = (cam.project(rect_centre(r)) - cam.viewport * 0.5).abs();
                if share(r) < GO_UP_FRAC && centred.x < cam.viewport.x && centred.y < cam.viewport.y
                {
                    events.push(CanvasEvent::ZoomOut);
                    self.nav_since = Some(now);
                    self.zoom_dir = 0;
                }
            }
        }
        if !cam.is_animating() {
            self.zoom_dir = 0;
        } else {
            ui.ctx().request_repaint();
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(zoom: f32) -> ViewKey {
        ViewKey {
            scene: 1,
            target: [0, 0],
            zoom: zoom.to_bits(),
            size: [800, 600],
        }
    }

    #[test]
    fn hover_gate_goes_idle_under_a_resting_pointer() {
        let mut g = HoverGate::default();
        let p = Some([10.0, 10.0]);
        assert_eq!(g.step(p, key(1.0), false), Gate::Settle);
        assert_eq!(g.step(p, key(1.0), false), Gate::Pick);
        for _ in 0..20 {
            assert_eq!(g.step(p, key(1.0), false), Gate::Idle);
        }
        // pointer motion asks again, once
        assert_eq!(g.step(Some([40.0, 10.0]), key(1.0), false), Gate::Pick);
        assert_eq!(g.step(Some([40.0, 10.0]), key(1.0), false), Gate::Idle);
        // while the camera moves nothing is asked; after it rests: one settle frame, one pick
        assert_eq!(g.step(p, key(2.0), true), Gate::Idle);
        assert_eq!(g.step(p, key(3.0), false), Gate::Settle);
        assert_eq!(g.step(p, key(3.0), false), Gate::Pick);
        assert_eq!(g.step(p, key(3.0), false), Gate::Idle);
        // leaving and returning asks again
        assert_eq!(g.step(None, key(3.0), false), Gate::Idle);
        assert_eq!(g.step(p, key(3.0), false), Gate::Pick);
    }
}
