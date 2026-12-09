//! The interactive view of the canvas: camera, input handling and motion. No GPU code here, so
//! the exact behaviour of the windowed canvas (resize, inertia, smooth zoom, scene flights, when
//! to repaint) is testable headless.

use std::collections::HashSet;

use crate::shown::{ItemClass, Shown};
use glam::Vec2;
use rtlv_render::camera::{DIVE_IN_FRAC, FIT_FILL, GO_UP_FRAC};
use rtlv_render::{Camera, Id, Transition};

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

/// Zooming enters a box only once its labels are readable (logical pixels per world unit).
pub const DIVE_MIN_ZOOM: f32 = 0.9;
/// Further wheel / pinch zoom (natural logarithm of the factor) that enters a box which does
/// not enter by filling the width alone: a factor of 1.65, five wheel notches.
pub const DIVE_EXTRA: f32 = 0.5;

/// What the zoom-driven dive decision is made from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoomedBox {
    /// Box width / height as fractions of the viewport.
    pub share: [f32; 2],
    /// Logical pixels per world unit.
    pub zoom: f32,
    pub has_instances: bool,
    /// The view was reached by zooming out of a module.
    pub came_up: bool,
    /// Zoom-in applied since the box first qualified (natural logarithm of the factor).
    pub extra: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dive {
    /// Just zoom.
    No,
    /// The box fills the view: "keep scrolling to enter".
    Hint,
    Enter,
}

/// Does wheel / pinch zoom into this box enter it (ADR-0009)? Only a module with instances,
/// filling the view, at a readable zoom. A box filling the view by its height alone (tall) is
/// to be read and panned: it takes further zooming, as does any box right after zooming out.
pub fn dive_decision(b: &ZoomedBox) -> Dive {
    let [w, h] = b.share;
    if !b.has_instances || b.zoom < DIVE_MIN_ZOOM - 1e-3 || w.max(h) < DIVE_IN_FRAC {
        Dive::No
    } else if (w >= DIVE_IN_FRAC && !b.came_up) || b.extra >= DIVE_EXTRA {
        Dive::Enter
    } else {
        Dive::Hint
    }
}

fn share(cam: &Camera, r: [f32; 4]) -> [f32; 2] {
    [
        r[2] * cam.zoom / cam.viewport.x,
        r[3] * cam.zoom / cam.viewport.y,
    ]
}

/// What a live update asks the camera to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// The new items.
    pub items: Vec<Id>,
    /// World rectangle around them and what they are attached to.
    pub around: Option<[f32; 4]>,
}

/// The world rectangle to frame: the whole module if its text is comfortably readable as a whole
/// ([`DIVE_MIN_ZOOM`]; the new items in their context), else the new items with their surroundings if that is readable, else as many
/// of the new items as fit readably, boxes first.
fn readable_rect(cam: &Camera, scene: &Shown, target: &Target) -> Option<[f32; 4]> {
    let rs = scene.render_scene();
    // a hair of tolerance: the zoom is clamped to exactly this value
    let least = rs.legible_zoom * cam.pixels_per_point() * 0.999;
    let readable = |r: [f32; 4]| cam.frame_zoom(rs, r) >= least;
    let whole = rs.modules[rs.root()].rect;
    if cam.frame_zoom(rs, whole) >= DIVE_MIN_ZOOM * cam.pixels_per_point() {
        return Some(whole);
    }
    if let Some(r) = target.around.filter(|r| readable(*r)) {
        return Some(r);
    }
    let mut items: Vec<(u8, [f32; 4])> = target
        .items
        .iter()
        .filter_map(|id| {
            let class = match scene.class(*id) {
                ItemClass::Box => 0,
                ItemClass::Pin => 1,
                _ => 2,
            };
            Some((class, rs.bounds_of(&HashSet::from([*id]))?))
        })
        .collect();
    items.sort_by(|a, b| {
        (a.0, a.1[1], a.1[0])
            .partial_cmp(&(b.0, b.1[1], b.1[0]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut all = items.into_iter().map(|i| i.1);
    let mut acc = all.next().or(target.around)?;
    for r in all {
        let x = acc[0].min(r[0]);
        let y = acc[1].min(r[1]);
        let joined = [
            x,
            y,
            (acc[0] + acc[2]).max(r[0] + r[2]) - x,
            (acc[1] + acc[3]).max(r[1] + r[3]) - y,
        ];
        if readable(joined) {
            acc = joined;
        }
    }
    Some(acc)
}

/// The child box of the focus module under the screen position `px`.
fn child_at(scene: &Shown, cam: &Camera, px: Vec2) -> Option<(Id, [f32; 4])> {
    let rs = scene.render_scene();
    let p = cam.unproject(px);
    rs.modules[rs.root()]
        .children
        .iter()
        .map(|&c| (rs.modules[c].id, rs.modules[c].rect))
        .find(|(_, r)| p.x >= r[0] && p.x <= r[0] + r[2] && p.y >= r[1] && p.y <= r[1] + r[3])
}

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
    scene: Option<Shown>,
    camera: Option<Camera>,
    size_px: [u32; 2],
    ppp: f32,
    /// Unless the user has moved the view since it was last fitted, a resize fits again.
    follow: Follow,
    /// The module was too large to open readably as a whole.
    cropped: bool,
    pending_fly: Option<Id>,
    /// A reveal asked for before the camera existed.
    pending_reveal: Option<Id>,
    /// Sign of the wheel / pinch gesture still being applied (zoom-driven dive and up).
    zoom_dir: i8,
    zoom_cursor: Vec2,
    /// A dive/up was requested by zooming and the new scene has not arrived yet.
    nav_since: Option<f64>,
    last_move: f64,
    drag: Drag,
    /// Child boxes zooming may enter (see [`View::set_enterable`]).
    enterable: HashSet<Id>,
    /// The box waiting for further zoom, and the zoom-in applied since it qualified.
    armed: Option<(Id, f32)>,
    /// Zooming asked to go up; and: the current view was reached that way.
    zooming_up: bool,
    came_up: bool,
}

/// How the view was last fitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Follow {
    /// The user moved it.
    #[default]
    Free,
    /// First view of a module: the whole of it, but never below the readable zoom.
    Open,
    /// Everything ("fit to window").
    Full,
}

/// Fit for the first view of a module. A module too large to read as a whole is shown at its
/// readable zoom with the inputs (left) side in view; returns `true` in that case.
fn open_view(cam: &mut Camera, scene: &Shown) -> bool {
    let rs = scene.render_scene();
    if cam.fit_legible(rs) {
        return false;
    }
    let frame = rs.modules[rs.root()].rect;
    let ppp = cam.pixels_per_point();
    let zoom = rs.legible_zoom * ppp;
    let visible = cam.viewport / zoom;
    let mut centre = rect_centre(frame);
    if frame[2] > visible.x {
        centre.x = frame[0] - 16.0 * ppp / zoom + visible.x * 0.5;
    }
    // a rectangle whose fit is exactly the readable zoom
    let size = cam.viewport * (FIT_FILL / zoom);
    cam.fit_rect([
        centre.x - size.x * 0.5,
        centre.y - size.y * 0.5,
        size.x,
        size.y,
    ]);
    true
}

/// What the pointer drag in progress does.
#[derive(Default)]
enum Drag {
    #[default]
    None,
    Pan,
    /// A box or boundary tag follows the pointer; the shown scene is a live copy of `base`.
    Item {
        base: Shown,
        key: String,
        start: [f32; 2],
        grab: Vec2,
        at: [f32; 2],
    },
    /// Rubber band from `from` (world) to `to` (world).
    Band {
        from: Vec2,
        to: Vec2,
    },
}

/// The draggable item (box or boundary tag) under the world point `p`.
pub fn movable_at(scene: &Shown, p: Vec2) -> Option<(&str, Id, [f32; 4])> {
    scene
        .movable()
        .iter()
        .filter(|(_, _, r)| p.x >= r[0] && p.x <= r[0] + r[2] && p.y >= r[1] && p.y <= r[1] + r[3])
        .min_by(|a, b| (a.2[2] * a.2[3]).total_cmp(&(b.2[2] * b.2[3])))
        .map(|(k, id, r)| (k.as_str(), *id, *r))
}

/// CPU hit test (used when there is no GPU picking): a port or wire within `slack` world units,
/// otherwise the box or tag containing the point.
pub fn pick_at(scene: &Shown, p: Vec2, slack: f32) -> Option<Id> {
    let near = scene.select_in_rect([p.x - slack, p.y - slack, 2.0 * slack, 2.0 * slack]);
    let pin = near
        .iter()
        .copied()
        .find(|id| scene.class(*id) != ItemClass::Wire);
    pin.or_else(|| movable_at(scene, p).map(|m| m.1))
        .or_else(|| near.first().copied())
}

fn multi(m: egui::Modifiers) -> bool {
    m.shift || m.ctrl || m.command
}

fn rect_centre(r: [f32; 4]) -> Vec2 {
    Vec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
}

impl View {
    pub fn scene(&self) -> Option<&Shown> {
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
                let s = s.render_scene();
                c.fit_zoom(s.modules[s.root()].rect) / c.pixels_per_point()
            }),
            animating: c.is_animating(),
            following_fit: self.follow != Follow::Free,
            cropped: self.cropped && self.follow == Follow::Open,
            enter_hint: self.armed.is_some(),
        })
    }

    pub fn key(&self) -> Option<ViewKey> {
        let c = self.camera.as_ref()?;
        let s = self.scene.as_ref()?;
        Some(ViewKey {
            scene: s.ptr(),
            target: [c.target.x.to_bits(), c.target.y.to_bits()],
            zoom: c.zoom.to_bits(),
            size: self.size_px,
        })
    }

    /// A new focus scene: the camera flies there from the current view (dive / rise), stays put
    /// when only the layout of the same module changed, and fades in otherwise.
    pub fn set_scene(&mut self, scene: Shown) {
        let old = self.scene.replace(scene.clone());
        self.nav_since = None;
        self.zoom_dir = 0;
        self.pending_fly = None;
        self.pending_reveal = None;
        self.enterable.clear();
        self.armed = None;
        let zoomed_up = std::mem::take(&mut self.zooming_up);
        if matches!(self.drag, Drag::Item { .. }) {
            self.drag = Drag::None;
        }
        let (Some(cam), Some(old)) = (self.camera.as_mut(), old) else {
            return;
        };
        let how = cam.transition(old.render_scene(), scene.render_scene());
        match how {
            Transition::Reshape => {}
            _ => self.came_up = zoomed_up,
        }
        match how {
            Transition::Dive | Transition::Rise => {
                self.cropped = open_view(cam, &scene);
                self.follow = Follow::Open;
            }
            Transition::Jump => {
                cam.zoom *= 0.88;
                self.cropped = open_view(cam, &scene);
                self.follow = Follow::Open;
            }
            Transition::Reshape => match self.follow {
                Follow::Free => {}
                Follow::Open => self.cropped = open_view(cam, &scene),
                Follow::Full => cam.fit(scene.render_scene()),
            },
        }
    }

    /// Child boxes of the current scene that zooming may enter.
    pub fn set_enterable(&mut self, ids: HashSet<Id>) {
        self.enterable = ids;
    }

    /// A new version of what is shown (live update). With a `frame` target the camera goes
    /// there; without one the surviving item nearest the centre stays where it is on screen.
    pub fn update_scene(&mut self, scene: Shown, frame: Option<&Target>) {
        let (Some(cam), Some(old)) = (self.camera.as_mut(), self.scene.clone()) else {
            self.set_scene(scene);
            return;
        };
        self.scene = Some(scene.clone());
        self.nav_since = None;
        self.zoom_dir = 0;
        self.pending_fly = None;
        self.pending_reveal = None;
        self.enterable.clear();
        self.armed = None;
        self.zooming_up = false;
        if matches!(self.drag, Drag::Item { .. }) {
            self.drag = Drag::None;
        }
        let (old, new) = (old.render_scene(), scene.render_scene());
        let hold = match frame {
            None => cam.nearest_survivor(old, new),
            Some(_) => None,
        };
        match cam.transition_holding(old, new, hold) {
            Transition::Reshape => {
                // anchored or framed: a later resize must not refit
                self.follow = Follow::Free;
                if let Some(t) = frame {
                    self.frame(t);
                }
            }
            _ => {
                self.came_up = false;
                self.cropped = open_view(cam, &scene);
                self.follow = Follow::Open;
                // a module readable as a whole shows everything anyway
                if self.cropped
                    && let Some(t) = frame
                {
                    self.frame(t);
                }
            }
        }
    }

    /// Bring `target` into view, readably. Never enters a box.
    pub fn frame(&mut self, target: &Target) {
        let (Some(cam), Some(sc)) = (self.camera.as_mut(), self.scene.as_ref()) else {
            return;
        };
        let Some(rect) = readable_rect(cam, sc, target) else {
            return;
        };
        if cam.frame_rect(sc.render_scene(), rect) {
            self.follow = Follow::Free;
            self.zoom_dir = 0;
            self.armed = None;
        }
    }

    /// Show the item in the context of its scene: the whole scene when it is readable as a
    /// whole, else the readable zoom centred on the item as far as the scene's edges allow (so
    /// its title shows when the item is near it). Never a close-up of the item.
    pub fn reveal(&mut self, id: Id) {
        let (Some(cam), Some(sc)) = (self.camera.as_mut(), self.scene.as_ref()) else {
            self.pending_reveal = Some(id);
            return;
        };
        let rs = sc.render_scene();
        let Some(r) = rs.bounds_of(&HashSet::from([id])) else {
            return;
        };
        self.zoom_dir = 0;
        self.armed = None;
        if cam.fit_legible(rs) {
            self.cropped = false;
            self.follow = Follow::Free;
            return;
        }
        let whole = rs.modules[rs.root()].rect;
        let zoom = rs.legible_zoom * cam.pixels_per_point();
        let visible = cam.viewport / zoom;
        let axis = |lo: f32, len: f32, item: f32, vis: f32| {
            if len <= vis {
                lo + len * 0.5
            } else {
                item.clamp(lo + vis * 0.5, lo + len - vis * 0.5)
            }
        };
        let c = rect_centre(r);
        let centre = Vec2::new(
            axis(whole[0], whole[2], c.x, visible.x),
            axis(whole[1], whole[3], c.y, visible.y),
        );
        // a rectangle whose fit is exactly the readable zoom
        let size = cam.viewport * (FIT_FILL / zoom);
        cam.fit_rect([
            centre.x - size.x * 0.5,
            centre.y - size.y * 0.5,
            size.x,
            size.y,
        ]);
        self.cropped = true;
        self.follow = Follow::Free;
    }

    pub fn fly_to(&mut self, id: Id) {
        let (Some(cam), Some(sc)) = (self.camera.as_mut(), self.scene.as_ref()) else {
            self.pending_fly = Some(id);
            return;
        };
        let rs = sc.render_scene();
        let Some(m) = rs.module_of(id).filter(|m| *m != rs.root()) else {
            return;
        };
        let r = rs.modules[m].rect;
        let (px, py) = (r[2] * FLY_PAD, r[3] * FLY_PAD);
        cam.fit_rect([r[0] - px, r[1] - py, r[2] + 2.0 * px, r[3] + 2.0 * py]);
        self.follow = Follow::Free;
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
                let mut cam = Camera::with_pixels_per_point(scene.render_scene(), view, ppp);
                // entrance: settle into the fitted view
                cam.zoom *= 0.9;
                self.cropped = open_view(&mut cam, &scene);
                self.camera = Some(cam);
                self.follow = Follow::Open;
                if let Some(id) = self.pending_fly.take() {
                    self.fly_to(id);
                }
                if let Some(id) = self.pending_reveal.take() {
                    self.reveal(id);
                }
            }
            Some(cam) if changed => {
                cam.set_pixels_per_point(ppp);
                cam.resize(view[0], view[1]);
                if self.follow != Follow::Free {
                    let still = !cam.is_animating();
                    if still {
                        // nothing in flight: the picture tracks the window edge exactly
                        let mut fresh =
                            Camera::with_pixels_per_point(scene.render_scene(), view, ppp);
                        fresh.rebase(cam.origin);
                        *cam = fresh;
                    }
                    if self.follow == Follow::Open {
                        self.cropped = open_view(cam, &scene);
                        while still && cam.is_animating() {
                            cam.update(0.1);
                        }
                    } else if !still {
                        cam.fit(scene.render_scene());
                    }
                }
            }
            Some(_) => {}
        }
    }

    /// The rubber band being drawn, as two world corners.
    pub fn band(&self) -> Option<[Vec2; 2]> {
        match self.drag {
            Drag::Band { from, to } => Some([from, to]),
            _ => None,
        }
    }

    /// Is any drag (pan, box, tag, rubber band) in progress?
    pub fn is_dragging(&self) -> bool {
        !matches!(self.drag, Drag::None)
    }

    /// Is a box or tag being dragged right now?
    pub fn dragging_item(&self) -> bool {
        matches!(self.drag, Drag::Item { .. })
    }

    pub fn command(&mut self, cmd: CanvasCmd) {
        let (Some(cam), Some(sc)) = (self.camera.as_mut(), self.scene.as_ref()) else {
            return;
        };
        let centre = cam.viewport * 0.5;
        let ppp = cam.pixels_per_point();
        match cmd {
            CanvasCmd::Fit => {
                cam.fit(sc.render_scene());
                self.follow = Follow::Full;
                return;
            }
            CanvasCmd::ZoomIn => cam.zoom_smooth(centre, ZOOM_STEP),
            CanvasCmd::ZoomOut => cam.zoom_smooth(centre, 1.0 / ZOOM_STEP),
            CanvasCmd::ActualSize => cam.zoom_smooth(centre, ppp / cam.zoom),
            // the content moves against the arrow, as when scrolling a page
            CanvasCmd::Pan(x, y) => cam.fling(Vec2::new(-x, -y) * KEY_FLING * ppp),
        }
        self.follow = Follow::Free;
        self.zoom_dir = 0;
        self.armed = None;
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
                    if let Some((id, extra)) = &mut self.armed
                        && child_at(&scene, cam, at).is_some_and(|c| c.0 == *id)
                    {
                        *extra = (*extra + factor.ln()).max(0.0);
                    }
                    self.zoom_dir = if factor > 1.0 { 1 } else { -1 };
                    self.zoom_cursor = at;
                    self.follow = Follow::Free;
                }
                // horizontal trackpad scroll pans
                if scroll.x.abs() > 0.5 {
                    cam.target.x -= scroll.x * ppp / cam.zoom;
                    self.follow = Follow::Free;
                }
            }
        }
        let (origin, pointer, mods) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.latest_pos(),
                i.modifiers,
            )
        });
        if resp.drag_started() {
            let press = origin
                .or(resp.interact_pointer_pos())
                .unwrap_or(rect.center());
            let world = cam.unproject(to_px(press));
            let primary = resp.drag_started_by(egui::PointerButton::Primary);
            self.drag = if primary && multi(mods) {
                cam.stop();
                Drag::Band {
                    from: world,
                    to: world,
                }
            } else if let Some((key, _, r)) =
                movable_at(&scene, world).filter(|_| primary && !flying)
            {
                cam.stop();
                self.follow = Follow::Free;
                self.zoom_dir = 0;
                Drag::Item {
                    base: scene.clone(),
                    key: key.to_owned(),
                    start: [r[0], r[1]],
                    grab: world,
                    at: [r[0], r[1]],
                }
            } else {
                cam.drag_start();
                self.last_move = now;
                Drag::Pan
            };
        }
        let here = pointer.map(|p| cam.unproject(to_px(p)));
        if resp.dragged() || resp.drag_stopped() {
            match &mut self.drag {
                Drag::Pan => {
                    let d = resp.drag_delta() * ppp;
                    if d != egui::Vec2::ZERO {
                        cam.drag(Vec2::new(d.x, d.y), dt);
                        self.last_move = now;
                        self.follow = Follow::Free;
                        self.zoom_dir = 0;
                    }
                }
                Drag::Item {
                    base,
                    key,
                    start,
                    grab,
                    at,
                } => {
                    if let Some(w) = here {
                        let d = w - *grab;
                        let new = [(start[0] + d.x).round(), (start[1] + d.y).round()];
                        if new != *at {
                            *at = new;
                            self.scene = Some(base.moved(key, new));
                        }
                    }
                    ui.ctx().request_repaint();
                }
                Drag::Band { to, .. } => {
                    if let Some(w) = here {
                        *to = w;
                    }
                    ui.ctx().request_repaint();
                }
                Drag::None => {}
            }
        }
        if resp.drag_stopped() {
            match std::mem::take(&mut self.drag) {
                Drag::Pan => {
                    if now - self.last_move > REST_SECS {
                        cam.stop();
                    } else {
                        cam.drag_end();
                    }
                }
                Drag::Item {
                    base,
                    key,
                    start,
                    at,
                    ..
                } => {
                    if (at[0] - start[0]).abs() > 0.5 || (at[1] - start[1]).abs() > 0.5 {
                        events.push(CanvasEvent::Moved {
                            def_name: base.arrangement_key().to_owned(),
                            key,
                            pos: at,
                        });
                    } else {
                        self.scene = Some(base);
                    }
                }
                Drag::Band { from, to } => events.push(CanvasEvent::BoxSelect([
                    from.x.min(to.x),
                    from.y.min(to.y),
                    (to.x - from.x).abs(),
                    (to.y - from.y).abs(),
                ])),
                Drag::None => {}
            }
        }
        cam.update(dt);
        let Some(scene) = self.scene.clone() else {
            return events;
        };

        // semantic zoom: wheeling far enough into a box dives, far enough out goes up
        if self.nav_since.is_some_and(|t| now - t > ZOOM_NAV_TIMEOUT) {
            self.nav_since = None;
        }
        let qualify = |cam: &Camera, id: Id, r: [f32; 4], extra: f32| {
            dive_decision(&ZoomedBox {
                share: share(cam, r),
                zoom: cam.zoom / ppp,
                has_instances: self.enterable.contains(&id),
                came_up: self.came_up,
                extra,
            })
        };
        // a framing the program started never enters or leaves a module
        if self.zoom_dir != 0
            && self.nav_since.is_none()
            && cam.scene_link().is_none()
            && !cam.is_programmatic()
        {
            let rs = scene.render_scene();
            if self.zoom_dir > 0 {
                if let Some((id, r)) = child_at(&scene, cam, self.zoom_cursor) {
                    let extra = self.armed.filter(|a| a.0 == id).map_or(0.0, |a| a.1);
                    match qualify(cam, id, r, extra) {
                        Dive::No => self.armed = None,
                        Dive::Hint => self.armed = Some((id, extra)),
                        Dive::Enter => {
                            events.push(CanvasEvent::ZoomInto(id));
                            self.nav_since = Some(now);
                            self.zoom_dir = 0;
                            self.armed = None;
                        }
                    }
                }
            } else {
                let r = rs.modules[rs.root()].rect;
                let centred = (cam.project(rect_centre(r)) - cam.viewport * 0.5).abs();
                let [w, h] = share(cam, r);
                if w.max(h) < GO_UP_FRAC && centred.x < cam.viewport.x && centred.y < cam.viewport.y
                {
                    events.push(CanvasEvent::ZoomOut);
                    self.nav_since = Some(now);
                    self.zoom_dir = 0;
                    self.zooming_up = true;
                }
            }
        }
        // the offer to enter lasts while its box still qualifies and is in view
        if let Some((id, extra)) = self.armed {
            let rs = scene.render_scene();
            let kept = rs.modules[rs.root()]
                .children
                .iter()
                .map(|&c| &rs.modules[c])
                .find(|m| m.id == id)
                .is_some_and(|m| {
                    let a = cam.project(Vec2::new(m.rect[0], m.rect[1]));
                    let b = cam.project(Vec2::new(m.rect[0] + m.rect[2], m.rect[1] + m.rect[3]));
                    let visible =
                        b.x > 0.0 && b.y > 0.0 && a.x < cam.viewport.x && a.y < cam.viewport.y;
                    visible && qualify(cam, id, m.rect, extra) != Dive::No
                });
            if !kept {
                self.armed = None;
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
    fn dive_needs_readable_text_instances_and_for_tall_boxes_more_zoom() {
        let wide = ZoomedBox {
            share: [0.8, 0.4],
            zoom: 1.2,
            has_instances: true,
            came_up: false,
            extra: 0.0,
        };
        let with = |f: &dyn Fn(&mut ZoomedBox)| {
            let mut b = wide;
            f(&mut b);
            dive_decision(&b)
        };
        assert_eq!(dive_decision(&wide), Dive::Enter);
        assert_eq!(with(&|b| b.share = [0.74, 0.5]), Dive::No, "not filling");
        assert_eq!(with(&|b| b.zoom = 0.89), Dive::No, "text too small");
        assert_eq!(with(&|b| b.zoom = 0.9), Dive::Enter);
        assert_eq!(with(&|b| b.has_instances = false), Dive::No);
        assert_eq!(
            with(&|b| {
                b.has_instances = false;
                b.extra = 10.0;
                b.share = [3.0, 9.0];
            }),
            Dive::No,
            "a leaf is never entered"
        );
        // tall: filled by height alone
        let tall = |extra| {
            with(&|b| {
                b.share = [0.3, 2.5];
                b.extra = extra;
            })
        };
        assert_eq!(tall(0.0), Dive::Hint);
        assert_eq!(tall(DIVE_EXTRA - 0.01), Dive::Hint);
        assert_eq!(tall(DIVE_EXTRA), Dive::Enter);
        // right after zooming out even a wide box takes more
        assert_eq!(with(&|b| b.came_up = true), Dive::Hint);
        assert_eq!(
            with(&|b| {
                b.came_up = true;
                b.extra = DIVE_EXTRA;
            }),
            Dive::Enter
        );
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
