//! Flat (0 degree) infinite-canvas camera with motion: smooth cursor-anchored zoom, inertial
//! panning, animated fit / dive / up, and animated hand-over between two scenes, plus the
//! hierarchical focus state machine.
//!
//! World is y-down. Zoom is "physical pixels per world unit"; `target` is the world point at the
//! viewport centre. Call [`Camera::update`] every frame with the elapsed time and keep requesting
//! repaints while [`Camera::is_animating`].

use crate::scene::{Id, ItemKind, RectInst, Scene};
use glam::Vec2;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// Duration of dive / up / fit animations, seconds (>= 200 ms).
pub const ANIM_SECS: f32 = 0.38;
/// A child of the focus module whose screen width reaches this fraction of the viewport width
/// becomes the new front layer ("dive").
pub const DIVE_IN_FRAC: f32 = 0.75;
/// When the focus module shrinks below this fraction of the viewport width the parent becomes the
/// front layer again. Lower than `DIVE_IN_FRAC` after a dive (hysteresis, no flip-flop).
pub const GO_UP_FRAC: f32 = 0.42;
/// Fraction of the viewport a fitted rect occupies.
pub const FIT_FILL: f32 = 0.92;
/// Fitting never magnifies beyond this many logical pixels per world unit.
pub const FIT_MAX_ZOOM: f32 = 1.6;
/// Margin [`Camera::frame_rect`] leaves around the framed rect: the view spans `1 + FRAME_PAD`
/// times the rect along its tighter axis.
pub const FRAME_PAD: f32 = 0.25;
/// [`Camera::frame_rect`] never magnifies beyond this many logical pixels per world unit.
pub const FRAME_MAX_ZOOM: f32 = 1.5;
/// Smooth zoom approach rate (1/s).
const ZOOM_RATE: f32 = 20.0;
/// Inertial pan velocity decay (1/s) and the speed (px/s) at which it stops.
const FRICTION: f32 = 5.5;
const STOP_SPEED: f32 = 12.0;

pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

pub fn should_dive_in(child_screen_w: f32, viewport_w: f32) -> bool {
    child_screen_w >= DIVE_IN_FRAC * viewport_w
}

pub fn should_go_up(focus_screen_w: f32, viewport_w: f32) -> bool {
    focus_screen_w < GO_UP_FRAC * viewport_w
}

#[derive(Clone, Copy, Debug)]
struct MoveAnim {
    from_target: Vec2,
    to_target: Vec2,
    from_zoom: f32,
    to_zoom: f32,
    t: f32,
}

impl MoveAnim {
    /// View at eased progress `e`. When the zoom changes, the motion is a straight zoom about
    /// one fixed screen point (no swoop).
    fn at(&self, e: f32) -> (Vec2, f32) {
        let zoom = (self.from_zoom.ln() * (1.0 - e) + self.to_zoom.ln() * e).exp();
        let span = 1.0 / self.to_zoom - 1.0 / self.from_zoom;
        let w = if (self.to_zoom / self.from_zoom).ln().abs() > 0.02 {
            (1.0 / zoom - 1.0 / self.from_zoom) / span
        } else {
            e
        };
        (self.from_target.lerp(self.to_target, w), zoom)
    }
}

#[derive(Clone, Copy, Debug)]
struct LayerAnim {
    from: f32,
    to: f32,
    t: f32,
}

#[derive(Clone, Copy, Debug)]
struct ZoomGoal {
    px: Vec2,
    world: Vec2,
    ln: f32,
}

/// Relation between the previous and the current scene during an animated hand-over: a point `p`
/// of the old scene lies at `p * scale + offset` in the new one; `t` runs 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLink {
    pub scale: f32,
    pub offset: Vec2,
    pub t: f32,
}

/// An item held still through the swap to scene `generation`: the camera already sits at its
/// final place, `delta` away from where it was; the renderer takes that shift back in step with
/// the morph. `seq` lets the renderer use each hold once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hold {
    pub generation: u64,
    pub delta: Vec2,
    pub seq: u64,
}

static HOLDS: AtomicU64 = AtomicU64::new(1);

/// The rect that stands for an item when it is held still: its largest one. `(style, kind,
/// ordinal)` names the same rect in another scene, the way the swap morph pairs them.
type Slot = (u32, u32, u32);

/// Anchor of every item with a stable key: absolute (f64) rects by slot, in scene order.
fn keyed_rects(s: &Scene) -> HashMap<u64, Vec<(Slot, [f64; 4])>> {
    let mut seen: HashMap<(u64, u32, u32), u32> = HashMap::new();
    let mut out: HashMap<u64, Vec<(Slot, [f64; 4])>> = HashMap::new();
    let abs = |r: [f32; 4]| {
        [
            s.origin[0] + r[0] as f64,
            s.origin[1] + r[1] as f64,
            r[2] as f64,
            r[3] as f64,
        ]
    };
    for r in &s.rects {
        let RectInst {
            id, style, kind, ..
        } = *r;
        let key = s.items.get(id as usize).map_or(0, |i| i.key);
        if id == 0 || key == 0 {
            continue;
        }
        let n = seen.entry((key, style, kind as u32)).or_default();
        out.entry(key)
            .or_default()
            .push(((style, kind as u32, *n), abs(r.rect)));
        *n += 1;
    }
    // modules without any rect of their own
    for m in &s.modules {
        let key = s.items[m.id.0 as usize].key;
        if key != 0 {
            out.entry(key)
                .or_insert_with(|| vec![((u32::MAX, 0, 0), abs(m.rect))]);
        }
    }
    out
}

fn largest(v: &[(Slot, [f64; 4])]) -> (Slot, [f64; 4]) {
    let mut best = v[0];
    for e in &v[1..] {
        if e.1[2] * e.1[3] > best.1[2] * best.1[3] {
            best = *e;
        }
    }
    best
}

fn mid(r: [f64; 4]) -> [f64; 2] {
    [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5]
}

/// How far the centre of item `key` moved from `old` to `new` (world units).
fn displacement(old: &Scene, new: &Scene, key: u64) -> Option<Vec2> {
    let (o, n) = (keyed_rects(old), keyed_rects(new));
    let (slot, a) = largest(o.get(&key)?);
    let nv = n.get(&key)?;
    let b = nv
        .iter()
        .find(|e| e.0 == slot)
        .map_or_else(|| largest(nv).1, |e| e.1);
    let (a, b) = (mid(a), mid(b));
    Some(Vec2::new((b[0] - a[0]) as f32, (b[1] - a[1]) as f32))
}

fn root_key(s: &Scene) -> u64 {
    s.items[s.modules[s.root()].id.0 as usize].key
}

/// What [`Camera::transition`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// Into a child of the old focus module (animated).
    Dive,
    /// Out to the parent (animated).
    Rise,
    /// Same focus module, new layout (expand / collapse): the view stays put.
    Reshape,
    /// Unrelated scene: the camera jumped to fit it.
    Jump,
}

#[derive(Clone, Debug)]
pub struct Camera {
    /// Camera-local origin in absolute (f64) world coordinates. `target` is relative to it, as are
    /// scene instance coordinates relative to `Scene::origin`; the renderer reconciles the two in
    /// f64, so designs far from (0, 0) keep sub-pixel precision. Copied from the scene by `new`.
    pub origin: [f64; 2],
    pub target: Vec2,
    pub zoom: f32,
    pub viewport: Vec2,
    pub min_zoom: f32,
    pub max_zoom: f32,
    ppp: f32,
    /// Module indices root..=focus.
    focus: Vec<usize>,
    layer_f: f32,
    layer_anim: Option<LayerAnim>,
    move_anim: Option<MoveAnim>,
    zoom_goal: Option<ZoomGoal>,
    velocity: Vec2,
    dragging: bool,
    link: Option<SceneLink>,
    /// The view was last moved by [`Camera::frame_rect`], not by the user.
    programmatic: bool,
    hold: Option<Hold>,
}

fn centre(r: [f32; 4]) -> Vec2 {
    Vec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
}

impl Camera {
    pub fn new(scene: &Scene, viewport: [f32; 2]) -> Camera {
        Self::with_pixels_per_point(scene, viewport, 1.0)
    }

    /// Like [`Camera::new`] for a display with `ppp` physical pixels per logical pixel.
    pub fn with_pixels_per_point(scene: &Scene, viewport: [f32; 2], ppp: f32) -> Camera {
        let mut cam = Camera {
            origin: scene.origin,
            target: Vec2::ZERO,
            zoom: 1.0,
            viewport: Vec2::from(viewport),
            min_zoom: 1e-4,
            max_zoom: 1e4,
            ppp: ppp.max(0.25),
            focus: vec![scene.root()],
            layer_f: 0.0,
            layer_anim: None,
            move_anim: None,
            zoom_goal: None,
            velocity: Vec2::ZERO,
            dragging: false,
            link: None,
            programmatic: false,
            hold: None,
        };
        cam.reset(scene);
        cam
    }

    /// Focus on the root of `scene`, fitted, without animation.
    fn reset(&mut self, scene: &Scene) {
        let root = scene.root();
        let r = scene.modules[root].rect;
        self.stop();
        self.programmatic = false;
        self.hold = None;
        self.link = None;
        self.layer_anim = None;
        self.origin = scene.origin;
        self.focus = vec![root];
        self.layer_f = scene.modules[root].layer as f32 + 1.0;
        self.set_limits(scene);
        self.target = centre(r);
        self.zoom = self.fit_zoom(r);
    }

    fn set_limits(&mut self, scene: &Scene) {
        let root = scene.root();
        let min_w = scene
            .modules
            .iter()
            .skip(1)
            .map(|m| m.rect[2])
            .fold(f32::MAX, f32::min);
        let fit = self.fit_zoom(scene.modules[root].rect);
        self.min_zoom = (fit * 0.35).min(0.25 * self.ppp);
        self.max_zoom = (self.fit_zoom_uncapped([0.0, 0.0, min_w, min_w * 0.2]) * 4.0)
            .max(8.0 * self.ppp)
            .max(fit * 8.0);
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        self.viewport = Vec2::new(w.max(1.0), h.max(1.0));
    }

    /// Physical pixels per logical pixel; LOD and text-legibility thresholds are in logical px.
    pub fn pixels_per_point(&self) -> f32 {
        self.ppp
    }

    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        let ppp = ppp.max(0.25);
        if ppp != self.ppp {
            let k = ppp / self.ppp;
            self.min_zoom *= k;
            self.max_zoom *= k;
            self.ppp = ppp;
        }
    }

    /// Current focus module (its children form the front layer).
    pub fn focus(&self) -> usize {
        *self.focus.last().unwrap()
    }

    pub fn focus_path(&self) -> &[usize] {
        &self.focus
    }

    /// Animated (fractional) index of the front layer.
    pub fn front_layer(&self) -> f32 {
        self.layer_f
    }

    /// True while any motion (animation, smooth zoom, inertia, scene hand-over) is unfinished.
    pub fn is_animating(&self) -> bool {
        self.layer_anim.is_some()
            || self.move_anim.is_some()
            || self.zoom_goal.is_some()
            || self.link.is_some()
            || (!self.dragging && self.velocity != Vec2::ZERO)
    }

    /// The running hand-over from the previous scene, if any.
    pub fn scene_link(&self) -> Option<SceneLink> {
        self.link
    }

    /// Cancels smooth zoom, inertia and camera moves (the view stays where it is).
    pub fn stop(&mut self) {
        self.move_anim = None;
        self.zoom_goal = None;
        self.velocity = Vec2::ZERO;
        self.dragging = false;
    }

    fn fit_zoom_uncapped(&self, rect: [f32; 4]) -> f32 {
        let zx = self.viewport.x * FIT_FILL / rect[2].max(1e-6);
        let zy = self.viewport.y * FIT_FILL / rect[3].max(1e-6);
        zx.min(zy)
    }

    pub fn fit_zoom(&self, rect: [f32; 4]) -> f32 {
        self.fit_zoom_uncapped(rect).min(FIT_MAX_ZOOM * self.ppp)
    }

    /// Moves the camera-local origin to `origin` (absolute f64) without changing the view: the
    /// target is shifted by the difference, computed in f64. Call after swapping to a scene whose
    /// `Scene::origin` differs, so that `target` stays small.
    pub fn rebase(&mut self, origin: [f64; 2]) {
        let d = [self.origin[0] - origin[0], self.origin[1] - origin[1]];
        self.translate(Vec2::new(d[0] as f32, d[1] as f32));
        self.origin = origin;
    }

    /// Shifts the view and any running motion by `d` world units.
    fn translate(&mut self, d: Vec2) {
        self.target += d;
        if let Some(m) = &mut self.move_anim {
            m.from_target += d;
            m.to_target += d;
        }
        if let Some(g) = &mut self.zoom_goal {
            g.world += d;
        }
    }

    /// Absolute world position of the target (f64).
    pub fn world_target(&self) -> [f64; 2] {
        [
            self.origin[0] + self.target.x as f64,
            self.origin[1] + self.target.y as f64,
        ]
    }

    /// World point under pixel `px`.
    pub fn unproject(&self, px: Vec2) -> Vec2 {
        self.target + (px - self.viewport * 0.5) / self.zoom
    }

    /// Pixel position of world point `p`.
    pub fn project(&self, p: Vec2) -> Vec2 {
        (p - self.target) * self.zoom + self.viewport * 0.5
    }

    /// World-space bounding box `[x0, y0, x1, y1]` of the viewport, padded.
    pub fn visible_aabb(&self, pad_frac: f32) -> [f32; 4] {
        let a = self.unproject(Vec2::ZERO);
        let b = self.unproject(self.viewport);
        let d = (b - a) * pad_frac;
        [a.x - d.x, a.y - d.y, b.x + d.x, b.y + d.y]
    }

    /// Immediately zooms by `factor` keeping the world point under `cursor` fixed.
    pub fn zoom_at(&mut self, cursor: Vec2, factor: f32) {
        self.stop();
        self.programmatic = false;
        let before = self.unproject(cursor);
        self.zoom = (self.zoom * factor).clamp(self.min_zoom, self.max_zoom);
        self.target += before - self.unproject(cursor);
    }

    /// Eased version of [`Camera::zoom_at`] for wheel / pinch input: successive calls accumulate.
    pub fn zoom_smooth(&mut self, cursor: Vec2, factor: f32) {
        self.programmatic = false;
        self.move_anim = None;
        self.velocity = Vec2::ZERO;
        let base = self.zoom_goal.map_or(self.zoom.ln(), |g| g.ln);
        let ln = (base + factor.max(1e-3).ln()).clamp(self.min_zoom.ln(), self.max_zoom.ln());
        self.zoom_goal = Some(ZoomGoal {
            px: cursor,
            world: self.unproject(cursor),
            ln,
        });
    }

    /// Immediate drag-pan: the world point under `from` ends up under `to`.
    pub fn pan_px(&mut self, from: Vec2, to: Vec2) {
        self.stop();
        self.programmatic = false;
        self.target -= (to - from) / self.zoom;
    }

    /// Starts a drag; stops any running motion ("catching" the canvas).
    pub fn drag_start(&mut self) {
        self.stop();
        self.programmatic = false;
        self.dragging = true;
    }

    /// Drags by `delta` pixels over `dt` seconds, remembering the velocity for inertia.
    pub fn drag(&mut self, delta: Vec2, dt: f32) {
        self.programmatic = false;
        self.dragging = true;
        self.move_anim = None;
        self.zoom_goal = None;
        self.target -= delta / self.zoom;
        let v = delta / dt.max(1.0 / 240.0);
        let k = (dt * 30.0).clamp(0.15, 1.0);
        self.velocity = self.velocity.lerp(v, k);
    }

    /// Releases a drag: the canvas keeps gliding and slows down.
    pub fn drag_end(&mut self) {
        self.dragging = false;
        if self.velocity.length() < STOP_SPEED * 4.0 * self.ppp {
            self.velocity = Vec2::ZERO;
        }
    }

    /// Throws the canvas with `velocity` pixels per second.
    pub fn fling(&mut self, velocity: Vec2) {
        self.stop();
        self.programmatic = false;
        self.velocity = velocity;
    }

    fn start_move(&mut self, rect: [f32; 4]) {
        let to_zoom = self.fit_zoom(rect).clamp(self.min_zoom, self.max_zoom);
        self.stop();
        self.programmatic = false;
        self.move_anim = Some(MoveAnim {
            from_target: self.target,
            to_target: centre(rect),
            from_zoom: self.zoom,
            to_zoom,
            t: 0.0,
        });
    }

    /// Animated fit of an arbitrary world rectangle.
    pub fn fit_rect(&mut self, rect: [f32; 4]) {
        self.start_move(rect);
    }

    /// Zoom [`Camera::frame_rect`] ends at: `rect` with its margin, no further out than the fit
    /// of the focus module and no closer than [`FRAME_MAX_ZOOM`].
    pub fn frame_zoom(&self, scene: &Scene, rect: [f32; 4]) -> f32 {
        let k = 1.0 + FRAME_PAD;
        let zx = self.viewport.x / (rect[2].abs() * k).max(1e-6);
        let zy = self.viewport.y / (rect[3].abs() * k).max(1e-6);
        let hi = FRAME_MAX_ZOOM * self.ppp;
        let lo = self.fit_zoom(scene.modules[self.focus()].rect).min(hi);
        zx.min(zy).clamp(lo, hi).clamp(self.min_zoom, self.max_zoom)
    }

    /// Animated, program-initiated framing of a scene-local world rect (for example the items an
    /// update added). Any user input interrupts it. Until the next user input or explicit
    /// navigation, [`Camera::is_programmatic`] is true and [`Camera::auto_focus`] does nothing,
    /// so it never triggers a dive. Returns false, doing nothing, while the user is dragging.
    pub fn frame_rect(&mut self, scene: &Scene, rect: [f32; 4]) -> bool {
        if self.dragging {
            return false;
        }
        self.rebase(scene.origin);
        let to_zoom = self.frame_zoom(scene, rect);
        self.stop();
        self.link = None;
        self.programmatic = true;
        self.move_anim = Some(MoveAnim {
            from_target: self.target,
            to_target: centre(rect),
            from_zoom: self.zoom,
            to_zoom,
            t: 0.0,
        });
        true
    }

    /// True while the view is where (or on its way to where) [`Camera::frame_rect`] put it, with
    /// no user input since. Zoom-driven navigation must not act on such a view.
    pub fn is_programmatic(&self) -> bool {
        self.programmatic
    }

    /// Key of the item of `old` that survives in `new` and is nearest the centre of this view of
    /// `old`: the natural anchor for [`Camera::transition_holding`]. Boxes, ports and bundle
    /// connectors with a stable key count (not wires, not the focus module itself). Among items
    /// under the centre the smallest wins.
    pub fn nearest_survivor(&self, old: &Scene, new: &Scene) -> Option<u64> {
        let (o, n) = (keyed_rects(old), keyed_rects(new));
        let c = self.world_target();
        let skip = [root_key(old), root_key(new)];
        let mut best: Option<((f64, f64), u64)> = None;
        for item in &old.items {
            let key = item.key;
            if key == 0
                || skip.contains(&key)
                || matches!(item.kind, ItemKind::Edge | ItemKind::BundleEdge)
                || !n.contains_key(&key)
            {
                continue;
            }
            let Some(v) = o.get(&key) else { continue };
            let r = largest(v).1;
            let dx = (r[0] - c[0]).max(c[0] - r[0] - r[2]).max(0.0);
            let dy = (r[1] - c[1]).max(c[1] - r[1] - r[3]).max(0.0);
            let score = (dx * dx + dy * dy, r[2] * r[3]);
            if best.is_none_or(|(s, k)| (score, key) < (s, k)) {
                best = Some((score, key));
            }
        }
        best.map(|b| b.1)
    }

    /// The pending hold of the last [`Camera::transition_holding`].
    pub(crate) fn hold(&self) -> Option<Hold> {
        self.hold
    }

    fn set_focus(&mut self, scene: &Scene, path: Vec<usize>) {
        let to = scene.modules[*path.last().unwrap()].layer as f32 + 1.0;
        self.focus = path;
        self.layer_anim = Some(LayerAnim {
            from: self.layer_f,
            to,
            t: 0.0,
        });
    }

    /// Animated fit of the current focus module.
    pub fn fit(&mut self, scene: &Scene) {
        let r = scene.modules[self.focus()].rect;
        self.start_move(r);
    }

    /// Animated fit of the focus module that does not zoom out past `scene.legible_zoom`: a
    /// module too large to be read as a whole is shown centred at that zoom, to be panned.
    /// Returns true if all of it is in view. [`Camera::fit`] still shows everything.
    pub fn fit_legible(&mut self, scene: &Scene) -> bool {
        let r = scene.modules[self.focus()].rect;
        let fit = self.fit_zoom(r);
        let floor = scene.legible_zoom * self.ppp;
        self.start_move(r);
        if fit >= floor {
            return true;
        }
        if let Some(m) = &mut self.move_anim {
            m.to_zoom = floor.clamp(self.min_zoom, self.max_zoom);
        }
        false
    }

    /// Dives to the module behind `id` (or its owner for ports/edges): the camera animates to fit it
    /// and it becomes the front layer. A childless module is framed while its parent stays in front.
    pub fn dive_to(&mut self, scene: &Scene, id: Id) -> bool {
        let Some(m) = scene.module_of(id) else {
            return false;
        };
        if m == 0 {
            return false;
        }
        let rect = scene.modules[m].rect;
        let focus_mod = if scene.modules[m].children.is_empty() {
            scene.modules[m].parent.filter(|p| *p != 0).unwrap_or(m)
        } else {
            m
        };
        let path = scene.path_to(focus_mod);
        if path != self.focus {
            self.set_focus(scene, path);
        }
        self.start_move(rect);
        true
    }

    /// Reverse of a dive: parent becomes the front layer. Returns false at the root.
    pub fn up(&mut self, scene: &Scene) -> bool {
        if self.focus.len() <= 1 {
            return false;
        }
        let mut path = self.focus.clone();
        path.pop();
        let rect = scene.modules[*path.last().unwrap()].rect;
        self.set_focus(scene, path);
        self.start_move(rect);
        true
    }

    /// Moves this camera from scene `old` to scene `new` (both one-level scenes whose root module
    /// is the focus). Related scenes are found through [`crate::scene::Item::key`]: diving into
    /// a box and rising back are animated as one continuous zoom, a re-layout of the same module
    /// keeps the view. The renderer draws both scenes while [`Camera::scene_link`] is set.
    pub fn transition(&mut self, old: &Scene, new: &Scene) -> Transition {
        self.hold = None;
        let (ok, nk) = (root_key(old), root_key(new));
        let find = |s: &Scene, key: u64| {
            (key != 0)
                .then(|| {
                    s.modules
                        .iter()
                        .skip(2)
                        .find(|m| s.items[m.id.0 as usize].key == key)
                        .map(|m| m.rect)
                })
                .flatten()
        };
        if ok != 0 && ok == nk {
            self.rebase(new.origin);
            self.set_limits(new);
            self.focus = vec![new.root()];
            self.layer_f = new.modules[new.root()].layer as f32 + 1.0;
            self.layer_anim = None;
            return Transition::Reshape;
        }
        let (old_frame, new_frame) = (old.modules[old.root()].rect, new.modules[new.root()].rect);
        // (box in the parent scene, frame of the child scene, diving)
        let related = find(old, nk)
            .map(|b| (b, new_frame, true))
            .or_else(|| find(new, ok).map(|b| (b, old_frame, false)));
        let Some((bx, frame, dive)) = related else {
            self.reset(new);
            return Transition::Jump;
        };
        let (target, zoom) = (self.target, self.zoom);
        // child frame -> parent box: p_parent = bx.c + (p_child - frame.c) / s
        let s = (frame[2] / bx[2].max(1e-6)).max(frame[3] / bx[3].max(1e-6));
        let (scale, offset, start_target, start_zoom) = if dive {
            (
                s,
                centre(frame) - centre(bx) * s,
                centre(frame) + (target - centre(bx)) * s,
                zoom / s,
            )
        } else {
            (
                1.0 / s,
                centre(bx) - centre(frame) / s,
                centre(bx) + (target - centre(frame)) / s,
                zoom * s,
            )
        };
        self.reset(new);
        let (end_target, end_zoom) = (self.target, self.zoom);
        self.target = start_target;
        self.zoom = start_zoom;
        self.move_anim = Some(MoveAnim {
            from_target: start_target,
            to_target: end_target,
            from_zoom: start_zoom,
            to_zoom: end_zoom,
            t: 0.0,
        });
        self.link = Some(SceneLink {
            scale,
            offset,
            t: 0.0,
        });
        if dive {
            Transition::Dive
        } else {
            Transition::Rise
        }
    }

    /// [`Camera::transition`] that, when `new` is a new version of the same root, keeps the item
    /// with key `hold` at the same screen position, through the renderer's swap morph too. Call
    /// before `new` is first rendered. Running motion continues relative to the item. Without a
    /// key, or if the item is not in both scenes, or for other transitions, it is `transition`.
    pub fn transition_holding(
        &mut self,
        old: &Scene,
        new: &Scene,
        hold: Option<u64>,
    ) -> Transition {
        let how = self.transition(old, new);
        if how == Transition::Reshape
            && let Some(delta) = hold.and_then(|k| displacement(old, new, k))
        {
            self.translate(delta);
            self.hold = Some(Hold {
                generation: new.generation,
                delta,
                seq: HOLDS.fetch_add(1, Ordering::Relaxed),
            });
        }
        how
    }

    /// Zoom-driven focus changes: dive into the child under `cursor` once it fills enough of the
    /// viewport, go up when the focus module has become small. Only the layer animates; the camera
    /// position is untouched, so nothing jumps. Returns true if the focus changed.
    pub fn auto_focus(&mut self, scene: &Scene, cursor: Vec2) -> bool {
        if self.programmatic || self.layer_anim.is_some() {
            return false;
        }
        let f = self.focus();
        if self.focus.len() > 1
            && should_go_up(scene.modules[f].rect[2] * self.zoom, self.viewport.x)
        {
            let mut path = self.focus.clone();
            path.pop();
            self.set_focus(scene, path);
            return true;
        }
        let p = self.unproject(cursor);
        for &c in &scene.modules[f].children {
            let m = &scene.modules[c];
            let r = m.rect;
            let inside = p.x >= r[0] && p.x <= r[0] + r[2] && p.y >= r[1] && p.y <= r[1] + r[3];
            if inside && !m.children.is_empty() && should_dive_in(r[2] * self.zoom, self.viewport.x)
            {
                let mut path = self.focus.clone();
                path.push(c);
                self.set_focus(scene, path);
                return true;
            }
        }
        false
    }

    /// Advances all motion by `dt` seconds. Returns true while more updates are needed.
    pub fn update(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.1);
        if let Some(a) = &mut self.move_anim {
            a.t = (a.t + dt / ANIM_SECS).min(1.0);
            let (t, z) = a.at(ease_in_out_cubic(a.t));
            self.target = t;
            self.zoom = z;
            if a.t >= 1.0 {
                self.target = a.to_target;
                self.zoom = a.to_zoom;
                self.move_anim = None;
            }
        }
        if let Some(g) = self.zoom_goal {
            let cur = self.zoom.ln();
            let mut next = cur + (g.ln - cur) * (1.0 - (-dt * ZOOM_RATE).exp());
            if (g.ln - next).abs() < 2e-3 {
                next = g.ln;
                self.zoom_goal = None;
            }
            self.zoom = next.exp();
            self.target = g.world - (g.px - self.viewport * 0.5) / self.zoom;
        }
        if !self.dragging && self.velocity != Vec2::ZERO {
            let decay = (-dt * FRICTION).exp();
            self.target -= self.velocity * ((1.0 - decay) / FRICTION) / self.zoom;
            self.velocity *= decay;
            if self.velocity.length() < STOP_SPEED * self.ppp {
                self.velocity = Vec2::ZERO;
            }
        }
        if let Some(a) = &mut self.layer_anim {
            a.t = (a.t + dt / ANIM_SECS).min(1.0);
            self.layer_f = a.from + (a.to - a.from) * ease_in_out_cubic(a.t);
            if a.t >= 1.0 {
                self.layer_f = a.to;
                self.layer_anim = None;
            }
        }
        if let Some(l) = &mut self.link {
            l.t += dt / ANIM_SECS;
            // user input cancelled the flight: end the hand-over with it
            if l.t >= 1.0 || self.move_anim.is_none() {
                self.link = None;
            }
        }
        self.is_animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    fn setup() -> (Scene, Camera) {
        let s = demo::build(&demo::DemoConfig::small());
        let c = Camera::new(&s, [1280.0, 720.0]);
        (s, c)
    }

    fn settle(c: &mut Camera) -> f32 {
        let mut t = 0.0;
        while c.is_animating() {
            c.update(1.0 / 120.0);
            t += 1.0 / 120.0;
            assert!(t < 5.0, "motion never settles");
        }
        t
    }

    #[test]
    fn precision_at_1e7_offsets() {
        // Same view, once at the origin and once 1e7 units away (f64 origin + small target).
        let (_, c0) = setup();
        let mut far = c0.clone();
        far.origin = [1.0e7, -2.5e7];
        let w0 = c0.world_target();
        let w1 = far.world_target();
        assert!((w1[0] - w0[0] - 1.0e7).abs() < 1e-3);
        let cursor = Vec2::new(300.0, 200.0);
        let before = far.unproject(cursor);
        far.zoom_at(cursor, 1.7);
        assert!((before - far.unproject(cursor)).abs().max_element() < 1e-2);
        let px = far.project(before);
        far.rebase([1.0e7 - 100.0, -2.5e7 + 40.0]);
        assert!((far.project(before + Vec2::new(100.0, -40.0)) - px).length() < 0.05);
    }

    #[test]
    fn ease_endpoints() {
        assert_eq!(ease_in_out_cubic(0.0), 0.0);
        assert_eq!(ease_in_out_cubic(1.0), 1.0);
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 1e-6);
        const { assert!(ANIM_SECS >= 0.2) };
    }

    #[test]
    fn zoom_to_cursor_keeps_world_point_fixed() {
        let (_, mut c) = setup();
        for cursor in [Vec2::new(100.0, 80.0), Vec2::new(1200.0, 650.0)] {
            let before = c.unproject(cursor);
            for f in [1.3f32, 0.7, 2.0, 0.9] {
                c.zoom_at(cursor, f);
                assert!((c.unproject(cursor) - before).abs().max_element() < 1e-2);
            }
        }
    }

    #[test]
    fn smooth_zoom_is_anchored_monotonic_and_settles() {
        let (_, mut c) = setup();
        let cursor = Vec2::new(900.0, 200.0);
        let world = c.unproject(cursor);
        let z0 = c.zoom;
        c.zoom_smooth(cursor, 2.0);
        c.zoom_smooth(cursor, 1.5);
        assert!(c.is_animating());
        assert_eq!(c.zoom, z0, "nothing jumps before the first update");
        let mut prev = z0;
        while c.is_animating() {
            c.update(1.0 / 60.0);
            assert!(c.zoom >= prev - 1e-6);
            assert!((c.project(world) - cursor).length() < 0.2, "anchor drifted");
            prev = c.zoom;
        }
        assert!((c.zoom / z0 - 3.0).abs() < 1e-3);
        assert!(!c.update(1.0 / 60.0), "idle");
    }

    #[test]
    fn inertia_glides_decays_and_stops() {
        let (_, mut c) = setup();
        c.drag_start();
        for _ in 0..10 {
            c.drag(Vec2::new(12.0, 0.0), 1.0 / 60.0);
        }
        assert!(!c.is_animating(), "a held drag needs no repaints");
        let at_release = c.target;
        c.drag_end();
        assert!(c.is_animating());
        let mut steps = Vec::new();
        let mut prev = c.target;
        while c.is_animating() {
            c.update(1.0 / 60.0);
            steps.push(prev.x - c.target.x);
            prev = c.target;
        }
        assert!(
            c.target.x < at_release.x,
            "keeps moving in the drag direction"
        );
        assert!(
            steps.windows(2).all(|w| w[1] <= w[0] + 1e-4),
            "decelerates: {steps:?}"
        );
        assert!(steps.len() as f32 / 60.0 < 2.0, "settles quickly");
        // A slow release does not drift.
        c.drag_start();
        c.drag(Vec2::new(0.1, 0.0), 1.0 / 60.0);
        c.drag_end();
        assert!(!c.is_animating());
    }

    #[test]
    fn input_catches_a_flinging_canvas() {
        let (_, mut c) = setup();
        c.fling(Vec2::new(2000.0, 0.0));
        c.update(0.016);
        c.drag_start();
        let t = c.target;
        c.update(0.016);
        assert_eq!(c.target, t);
    }

    #[test]
    fn project_unproject_roundtrip() {
        let (_, c) = setup();
        let px = Vec2::new(321.0, 123.0);
        assert!((c.project(c.unproject(px)) - px).abs().max_element() < 0.05);
    }

    #[test]
    fn pan_moves_grabbed_point_with_cursor() {
        let (_, mut c) = setup();
        let (a, b) = (Vec2::new(300.0, 300.0), Vec2::new(380.0, 330.0));
        let w = c.unproject(a);
        c.pan_px(a, b);
        assert!((c.unproject(b) - w).abs().max_element() < 0.1);
    }

    #[test]
    fn dive_thresholds() {
        assert!(!should_dive_in(DIVE_IN_FRAC * 1000.0 - 1.0, 1000.0));
        assert!(should_dive_in(DIVE_IN_FRAC * 1000.0, 1000.0));
        assert!(should_go_up(GO_UP_FRAC * 1000.0 - 1.0, 1000.0));
        assert!(!should_go_up(GO_UP_FRAC * 1000.0, 1000.0));
        const { assert!(GO_UP_FRAC < DIVE_IN_FRAC) };
    }

    #[test]
    fn dive_to_reaches_exact_endpoints_and_up_reverses() {
        let (s, mut c) = setup();
        let (start_zoom, start_target, start_layer) = (c.zoom, c.target, c.front_layer());
        let child = s.modules[s.root()].children[0];
        assert!(c.dive_to(&s, s.modules[child].id));
        assert_eq!(c.focus(), child);
        let mut last = start_layer;
        let mut t = 0.0;
        while c.is_animating() {
            c.update(1.0 / 120.0);
            t += 1.0 / 120.0;
            assert!(c.front_layer() >= last - 1e-6, "monotonic");
            last = c.front_layer();
        }
        assert!(t >= 0.2, "animation takes at least 200 ms, took {t}");
        let r = s.modules[child].rect;
        assert_eq!(c.front_layer(), s.modules[child].layer as f32 + 1.0);
        assert!((c.zoom - c.fit_zoom(r)).abs() / c.zoom < 1e-4);
        assert!((c.target - centre(r)).length() < 1e-2);
        assert!(c.up(&s));
        settle(&mut c);
        assert_eq!(c.focus(), s.root());
        assert_eq!(c.front_layer(), start_layer);
        assert!((c.zoom - start_zoom).abs() / start_zoom < 1e-4);
        assert!((c.target - start_target).length() < 1e-2);
        assert!(!c.up(&s), "no parent above the root");
    }

    #[test]
    fn dive_to_leaf_keeps_parent_in_front() {
        let (s, mut c) = setup();
        let l1 = s.modules[s.root()].children[0];
        let l2 = s.modules[l1].children[0];
        let leaf = s.modules[l2].children[0];
        assert!(c.dive_to(&s, s.modules[leaf].id));
        assert_eq!(c.focus(), l2);
    }

    #[test]
    fn auto_focus_dives_and_returns_without_moving_camera() {
        let (s, mut c) = setup();
        let child = s.modules[s.root()].children[0];
        let r = s.modules[child].rect;
        c.target = centre(r);
        c.zoom = 0.9 * c.viewport.x / r[2];
        let cursor = c.viewport / 2.0;
        let (z0, t0) = (c.zoom, c.target);
        assert!(c.auto_focus(&s, cursor), "child fills > threshold");
        assert_eq!(c.focus(), child);
        assert_eq!((c.zoom, c.target), (z0, t0), "only the layer animates");
        settle(&mut c);
        assert!(!c.auto_focus(&s, cursor), "hysteresis");
        c.zoom = c.fit_zoom(s.modules[s.root()].rect);
        assert!(c.auto_focus(&s, cursor));
        assert_eq!(c.focus(), s.root());
    }

    /// Parent with one keyed box; child scene whose frame carries that key.
    fn pair() -> (Scene, Scene) {
        let mk = |root_key: u64, w: f32, h: f32, child: Option<(u64, [f32; 4])>| {
            let mut s = Scene::new();
            let top = s.add_module("", None, 0, [0.0, 0.0, w, h]);
            let root = s.add_module("r", Some(top), 1, [0.0, 0.0, w, h]);
            s.set_key(s.modules[root].id, root_key);
            if let Some((k, r)) = child {
                let m = s.add_module("c", Some(root), 2, r);
                s.set_key(s.modules[m].id, k);
            }
            s.finish();
            s
        };
        (
            mk(1, 1000.0, 600.0, Some((2, [700.0, 100.0, 200.0, 120.0]))),
            mk(2, 800.0, 480.0, None),
        )
    }

    #[test]
    fn scene_transition_dive_and_rise_start_where_the_old_view_was() {
        let (parent, child) = pair();
        let mut c = Camera::new(&parent, [1000.0, 600.0]);
        let corner_px = c.project(Vec2::new(700.0, 100.0));
        assert_eq!(c.transition(&parent, &child), Transition::Dive);
        // The child frame appears exactly where the box was.
        assert!((c.project(Vec2::ZERO) - corner_px).length() < 0.1);
        let l = c.scene_link().unwrap();
        // ...and the old scene mapped into new coordinates is where it was.
        assert!((Vec2::new(700.0, 100.0) * l.scale + l.offset).length() < 0.1);
        settle(&mut c);
        assert!(c.scene_link().is_none());
        assert!((c.target - Vec2::new(400.0, 240.0)).length() < 0.1);
        // And back up.
        let frame_px = c.project(Vec2::ZERO);
        assert_eq!(c.transition(&child, &parent), Transition::Rise);
        assert!((c.project(Vec2::new(700.0, 100.0)) - frame_px).length() < 0.1);
        settle(&mut c);
        assert!((c.target - Vec2::new(500.0, 300.0)).length() < 0.1);
    }

    #[test]
    fn scene_transition_reshape_keeps_view_and_unrelated_jumps() {
        let (parent, child) = pair();
        let mut c = Camera::new(&parent, [1000.0, 600.0]);
        c.zoom_at(Vec2::new(10.0, 10.0), 1.4);
        let view = (c.target, c.zoom);
        assert_eq!(c.transition(&parent, &parent), Transition::Reshape);
        assert_eq!((c.target, c.zoom), view);
        assert!(!c.is_animating());
        let (mut a, mut b) = (child.clone(), child);
        a.set_key(a.modules[1].id, 10);
        b.set_key(b.modules[1].id, 11);
        assert_eq!(c.transition(&a, &b), Transition::Jump);
        assert!(!c.is_animating());
    }

    #[test]
    fn pixels_per_point_scales_fit_cap_and_limits() {
        let s = demo::build(&demo::DemoConfig::small());
        let a = Camera::with_pixels_per_point(&s, [1280.0, 720.0], 1.0);
        let b = Camera::with_pixels_per_point(&s, [2560.0, 1440.0], 2.0);
        assert!((b.zoom / a.zoom - 2.0).abs() < 1e-4);
        assert!((b.max_zoom / a.max_zoom - 2.0).abs() < 1e-4);
    }

    #[test]
    fn frame_rect_pads_clamps_and_settles() {
        let (s, mut c) = setup();
        let root = s.modules[s.root()].rect;
        let fit = c.fit_zoom(root);
        // a rect between the two clamps: 25 % margin along the tighter axis
        let want = (1.0 / fit).max(1.0) * 0.5;
        let w = c.viewport.x / ((fit * FRAME_MAX_ZOOM).sqrt() * (1.0 + FRAME_PAD));
        let r = [root[0] + 100.0, root[1] + 50.0, w, w * 0.1 * want.min(1.0)];
        assert!(fit < FRAME_MAX_ZOOM, "{fit}");
        assert!(c.frame_rect(&s, r));
        assert!(c.is_animating() && c.is_programmatic());
        let t = settle(&mut c);
        assert!(t >= 0.2);
        assert!((c.target - centre(r)).length() < 1e-2);
        assert!((c.zoom * w * (1.0 + FRAME_PAD) - c.viewport.x).abs() < 0.5);
        // tiny: capped at 1.5 logical px per unit (scaled by ppp)
        c.frame_rect(&s, [10.0, 10.0, 1.0, 1.0]);
        settle(&mut c);
        assert!((c.zoom - FRAME_MAX_ZOOM).abs() < 1e-4);
        c.set_pixels_per_point(2.0);
        assert!((c.frame_zoom(&s, [10.0, 10.0, 1.0, 1.0]) - 2.0 * FRAME_MAX_ZOOM).abs() < 1e-4);
        c.set_pixels_per_point(1.0);
        // huge: no further out than the fit of the focus module
        c.frame_rect(&s, [root[0], root[1], root[2] * 9.0, root[3] * 9.0]);
        settle(&mut c);
        assert!((c.zoom - fit).abs() / fit < 1e-4);
    }

    #[test]
    fn framing_is_interruptible_and_never_dives() {
        let (s, mut c) = setup();
        let child = s.modules[s.root()].children[0];
        let r = s.modules[child].rect;
        let cursor = c.viewport / 2.0;
        // frame a sliver of a child: the child then fills far more than the dive threshold
        let small = [r[0] + r[2] * 0.5 - 1.0, r[1] + r[3] * 0.5 - 1.0, 2.0, 2.0];
        c.max_zoom = 1e4;
        assert!(c.frame_rect(&s, small));
        c.target = centre(r);
        c.zoom = 0.9 * c.viewport.x / r[2];
        assert!(!c.auto_focus(&s, cursor), "programmatic view never dives");
        // user input takes over at once
        c.frame_rect(&s, small);
        c.update(0.05);
        let at = (c.target, c.zoom);
        c.drag_start();
        assert!(!c.is_animating() && !c.is_programmatic());
        assert_eq!((c.target, c.zoom), at, "stops where it is");
        assert!(!c.frame_rect(&s, small), "refused during a drag");
        c.drag_end();
        c.frame_rect(&s, small);
        c.zoom_smooth(cursor, 1.1);
        assert!(!c.is_programmatic());
        settle(&mut c);
        c.target = centre(r);
        c.zoom = 0.9 * c.viewport.x / r[2];
        assert!(c.auto_focus(&s, cursor), "user zoom dives again");
    }

    /// One root (key 1) with keyed boxes carrying a card rect each.
    fn version(origin: [f64; 2], boxes: &[(u64, [f32; 4])]) -> Scene {
        let mut s = Scene::new();
        s.origin = origin;
        let top = s.add_module("", None, 0, [0.0, 0.0, 2000.0, 1200.0]);
        let root = s.add_module("r", Some(top), 1, [0.0, 0.0, 2000.0, 1200.0]);
        s.set_key(s.modules[root].id, 1);
        for &(key, r) in boxes {
            let m = s.add_module("c", Some(root), 2, r);
            let id = s.modules[m].id;
            s.set_key(id, key);
            s.push_rect(RectInst {
                rect: r,
                layer: 2.0,
                id: id.0,
                owner: root as u32,
                ..Default::default()
            });
        }
        s.finish();
        s
    }

    #[test]
    fn holding_keeps_the_item_on_screen_across_origins_and_motion() {
        let a = version([0.0, 0.0], &[(2, [100.0, 100.0, 200.0, 100.0])]);
        // other origin, item moved and resized
        let b = version([50.0, -20.0], &[(2, [600.0, 400.0, 300.0, 100.0])]);
        let mut c = Camera::new(&a, [1000.0, 600.0]);
        c.zoom_at(Vec2::new(200.0, 100.0), 1.7);
        let before = c.project(Vec2::new(200.0, 150.0));
        let zoom = c.zoom;
        assert_eq!(c.transition_holding(&a, &b, Some(2)), Transition::Reshape);
        assert!((c.project(Vec2::new(750.0, 450.0)) - before).length() < 0.05);
        assert_eq!(c.zoom, zoom);
        assert!(c.hold().is_some_and(|h| h.generation == b.generation));
        // unknown key: a plain re-layout, the world view stays
        let view = c.world_target();
        c.transition_holding(&b, &a, Some(99));
        assert!(c.hold().is_none());
        assert!((c.world_target()[0] - view[0]).abs() < 1e-3);
        // a smooth zoom in flight stays anchored relative to the held item
        let mut c = Camera::new(&a, [1000.0, 600.0]);
        let item = Vec2::new(200.0, 150.0);
        c.zoom_smooth(c.project(item), 2.0);
        let px = c.project(item);
        c.transition_holding(&a, &b, Some(2));
        settle(&mut c);
        assert!((c.project(Vec2::new(750.0, 450.0)) - px).length() < 0.2);
    }

    #[test]
    fn nearest_survivor_prefers_what_is_under_the_centre() {
        let a = version(
            [0.0, 0.0],
            &[
                (2, [100.0, 100.0, 200.0, 100.0]),
                (3, [900.0, 550.0, 200.0, 100.0]),
                (4, [1500.0, 900.0, 200.0, 100.0]),
            ],
        );
        let b = version(
            [0.0, 0.0],
            &[
                (2, [100.0, 100.0, 200.0, 100.0]),
                (4, [1500.0, 900.0, 200.0, 100.0]),
            ],
        );
        let mut c = Camera::new(&a, [1000.0, 600.0]);
        assert_eq!(c.nearest_survivor(&a, &a), Some(3), "under the centre");
        // 3 is gone in b; 2 vs 4 depends on where the view is
        c.target = Vec2::new(400.0, 300.0);
        assert_eq!(c.nearest_survivor(&a, &b), Some(2));
        c.target = Vec2::new(1500.0, 800.0);
        assert_eq!(c.nearest_survivor(&a, &b), Some(4));
        assert_eq!(c.nearest_survivor(&a, &version([0.0, 0.0], &[])), None);
    }
}
