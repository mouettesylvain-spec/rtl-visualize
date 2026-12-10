//! Canvas abstraction: the app talks to the central view only through [`CanvasBackend`], so the
//! panels are testable with [`FakeCanvas`] and the wgpu renderer is plugged in by [`RenderCanvas`].
//! Camera and input behaviour live in [`crate::view`].

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use rtlv_render::{Id, Theme};
use rtlv_scene::{IdTarget, ModuleScene};

pub use crate::shown::Shown;
pub use crate::view::Target;

#[derive(Clone, Debug, PartialEq)]
pub enum CanvasEvent {
    Click(Id),
    /// Ctrl/Shift click: add the item to, or remove it from, the signal selection.
    Toggle(Id),
    /// Shift-drag rubber band released: world rectangle `[x, y, w, h]`.
    BoxSelect([f32; 4]),
    /// A box or boundary tag was dragged and released at `pos` (scene coordinates).
    Moved {
        def_name: String,
        key: String,
        pos: [f32; 2],
    },
    DoubleClick(Id),
    /// Secondary click on an item (or on nothing): open the context menu there.
    Context(Option<Id>),
    Background,
    /// Wheel / pinch zoomed far into a box: dive.
    ZoomInto(Id),
    /// Wheel / pinch zoomed far out of the focus module: go up.
    ZoomOut,
}

/// Camera commands issued by buttons and keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CanvasCmd {
    Fit,
    ZoomIn,
    ZoomOut,
    /// 100 %: one world unit per logical pixel.
    ActualSize,
    /// Glide in a direction (unit vector, screen axes).
    Pan(f32, f32),
}

/// Observable camera state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewInfo {
    pub viewport_px: [f32; 2],
    /// Logical pixels per world unit.
    pub zoom: f32,
    pub target: [f32; 2],
    /// Zoom that would fit the focus module.
    pub fit_zoom: f32,
    pub animating: bool,
    /// A resize refits (the user has not moved the view since the last fit).
    pub following_fit: bool,
    /// The module was opened at its readable zoom and does not fit: pan, or fit to see all.
    pub cropped: bool,
    /// A box fills the view but zooming has to go on a little further to enter it.
    pub enter_hint: bool,
}

pub trait CanvasBackend {
    /// A new focus scene replaces the previous one (the camera flies or stays).
    fn set_scene(&mut self, scene: Shown);
    /// A new version of what is shown (live update): go to `frame`, or without one keep the
    /// nearest surviving item where it is.
    fn update_scene(&mut self, scene: Shown, _frame: Option<&Target>) {
        self.set_scene(scene);
    }
    /// Mark these items of the current scene as new; the marker fades. Empty removes it.
    fn mark_new(&mut self, _ids: HashSet<Id>) {}
    /// Bring the target into view.
    fn frame(&mut self, _target: &Target) {}
    fn set_selection(&mut self, id: Option<Id>);
    /// Colours to draw with (called every frame while a theme cross-fade runs).
    fn set_theme(&mut self, theme: &Theme);
    /// Animate the camera to the item.
    fn fly_to(&mut self, id: Id);
    /// Show the item within its scene at a readable zoom (the whole scene when readable).
    fn reveal(&mut self, id: Id) {
        self.fly_to(id);
    }
    /// Items drawn with the trace highlight (replaces the previous set; empty clears).
    fn set_highlight(&mut self, ids: HashSet<Id>);
    /// Items drawn as selected besides the single selection (multi-selection, previews).
    fn set_marked(&mut self, ids: HashSet<Id>);
    /// Child boxes of the current scene that zooming into may enter (modules with instances).
    /// Forgotten with the next scene.
    fn set_enterable(&mut self, _ids: HashSet<Id>) {}
    /// Screen rectangle (logical points) of a world rectangle, as of the last shown frame.
    fn screen_rect(&self, _world: [f32; 4]) -> Option<egui::Rect> {
        None
    }
    /// The scene as currently shown (differs from the one set while an item is dragged).
    fn shown_scene(&self) -> Option<Shown> {
        None
    }
    /// The item under the pointer.
    fn hovered(&self) -> Option<Id> {
        None
    }
    /// Is a drag in progress that a new scene would cut off?
    fn is_dragging(&self) -> bool {
        false
    }
    fn command(&mut self, cmd: CanvasCmd);
    /// Draw into `ui` (the whole central area) and report user interaction.
    fn show(&mut self, ui: &mut egui::Ui) -> Vec<CanvasEvent>;
    /// One-line frame statistics for the HUD.
    fn hud(&self) -> String;
    /// Camera state, if this backend has a camera.
    fn view_info(&self) -> Option<ViewInfo> {
        None
    }
}

/// Record of everything the app did to a [`FakeCanvas`] (shared with the test).
#[derive(Default, Debug)]
pub struct FakeState {
    pub scenes: usize,
    pub boxes: Vec<String>,
    pub selection: Option<Id>,
    pub dark: Option<bool>,
    pub flies: Vec<Id>,
    /// Items revealed in their scene.
    pub reveals: Vec<Id>,
    pub highlight: HashSet<Id>,
    pub marked: HashSet<Id>,
    pub enterable: HashSet<Id>,
    pub shows: usize,
    /// Items last marked as new.
    pub new_marks: HashSet<Id>,
    /// Every framing asked for.
    pub framed: Vec<Target>,
    /// Live updates received, with or without a framing.
    pub updates: usize,
    /// Size of the highlight set at every `show`: what each frame had lit.
    pub lit_frames: Vec<usize>,
    /// Pretend a drag is in progress.
    pub dragging: bool,
    /// Pretend the pointer is over this item.
    pub hover: Option<Id>,
    pub commands: Vec<CanvasCmd>,
    /// Events returned by the next `show`.
    pub queued: Vec<CanvasEvent>,
    /// Focus component of the testbench scene shown (`None`: an RTL module).
    pub testbench: Option<String>,
}

#[derive(Clone, Default)]
pub struct FakeCanvas(pub Arc<Mutex<FakeState>>);

impl CanvasBackend for FakeCanvas {
    fn set_scene(&mut self, scene: Shown) {
        let mut s = self.0.lock().unwrap();
        s.scenes += 1;
        // like the real canvas: ids of the old scene mean nothing in the new one
        s.highlight.clear();
        s.boxes = scene.boxes().into_iter().map(|b| b.1).collect();
        s.testbench = scene.tb().map(|t| t.path.clone());
    }
    fn update_scene(&mut self, scene: Shown, frame: Option<&Target>) {
        self.set_scene(scene);
        let mut s = self.0.lock().unwrap();
        s.updates += 1;
        s.framed.extend(frame.cloned());
    }
    fn mark_new(&mut self, ids: HashSet<Id>) {
        self.0.lock().unwrap().new_marks = ids;
    }
    fn frame(&mut self, target: &Target) {
        self.0.lock().unwrap().framed.push(target.clone());
    }
    fn set_selection(&mut self, id: Option<Id>) {
        self.0.lock().unwrap().selection = id;
    }
    fn set_theme(&mut self, theme: &Theme) {
        self.0.lock().unwrap().dark = Some(theme.light < 0.5);
    }
    fn is_dragging(&self) -> bool {
        self.0.lock().unwrap().dragging
    }
    fn hovered(&self) -> Option<Id> {
        self.0.lock().unwrap().hover
    }
    fn command(&mut self, cmd: CanvasCmd) {
        self.0.lock().unwrap().commands.push(cmd);
    }
    fn fly_to(&mut self, id: Id) {
        self.0.lock().unwrap().flies.push(id);
    }
    fn reveal(&mut self, id: Id) {
        self.0.lock().unwrap().reveals.push(id);
    }
    fn set_highlight(&mut self, ids: HashSet<Id>) {
        self.0.lock().unwrap().highlight = ids;
    }
    fn set_marked(&mut self, ids: HashSet<Id>) {
        self.0.lock().unwrap().marked = ids;
    }
    fn set_enterable(&mut self, ids: HashSet<Id>) {
        self.0.lock().unwrap().enterable = ids;
    }
    fn show(&mut self, ui: &mut egui::Ui) -> Vec<CanvasEvent> {
        let mut s = self.0.lock().unwrap();
        s.shows += 1;
        let lit = s.highlight.len();
        s.lit_frames.push(lit);
        ui.label("fake canvas");
        std::mem::take(&mut s.queued)
    }
    fn hud(&self) -> String {
        "fake".to_owned()
    }
}

/// (id, name) of every child box of the focus scene.
pub fn child_boxes(scene: &ModuleScene) -> Vec<(Id, String)> {
    scene
        .render_scene
        .modules
        .iter()
        .filter(|m| {
            matches!(
                scene.ids.get(m.id),
                Some(IdTarget::Module { inst: Some(_) })
            )
        })
        .map(|m| (m.id, m.name.clone()))
        .collect()
}

/// Minimal egui-only fallback: the child boxes as a clickable list. Used when no GPU is
/// available (and as the default canvas of headless tests of the real app wiring).
#[derive(Default)]
pub struct ListCanvas {
    boxes: Vec<(Id, String)>,
    selection: Option<Id>,
}

impl CanvasBackend for ListCanvas {
    fn set_scene(&mut self, scene: Shown) {
        self.boxes = scene.boxes();
        self.selection = None;
    }
    fn set_selection(&mut self, id: Option<Id>) {
        self.selection = id;
    }
    fn set_theme(&mut self, _theme: &Theme) {}
    fn command(&mut self, _cmd: CanvasCmd) {}
    fn fly_to(&mut self, _id: Id) {}
    fn set_highlight(&mut self, _ids: HashSet<Id>) {}
    fn set_marked(&mut self, _ids: HashSet<Id>) {}
    fn show(&mut self, ui: &mut egui::Ui) -> Vec<CanvasEvent> {
        let mut ev = Vec::new();
        ui.weak("No GPU canvas: child boxes of the focus module");
        for (id, name) in &self.boxes {
            let r = ui.selectable_label(self.selection == Some(*id), format!("box {name}"));
            if r.double_clicked() {
                ev.push(CanvasEvent::DoubleClick(*id));
            } else if r.clicked() {
                ev.push(CanvasEvent::Click(*id));
            }
        }
        ev
    }
    fn hud(&self) -> String {
        format!("list canvas, {} boxes", self.boxes.len())
    }
}

// ------------------------------------------------------------------ GPU canvas

pub use gpu::RenderCanvas;

mod gpu {
    use super::*;
    use crate::view::{Gate, HoverGate, View, movable_at, pick_at};
    use eframe::egui_wgpu::{self, CallbackTrait};
    use rtlv_render::renderer::PickHandle;
    use rtlv_render::{Camera, Renderer};

    /// Per-frame data handed to the paint callback. The `Renderer` itself lives in egui-wgpu's
    /// callback resources (it needs the device owned by eframe).
    struct Frame {
        scene: Shown,
        camera: Camera,
        theme: Theme,
        size_px: (u32, u32),
        hover: Option<Id>,
        selection: Option<Id>,
        highlight: HashSet<Id>,
        marked: HashSet<Id>,
    }

    impl CallbackTrait for Frame {
        fn prepare(
            &self,
            _device: &egui_wgpu::wgpu::Device,
            _queue: &egui_wgpu::wgpu::Queue,
            _screen: &egui_wgpu::ScreenDescriptor,
            _encoder: &mut egui_wgpu::wgpu::CommandEncoder,
            res: &mut egui_wgpu::CallbackResources,
        ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
            if let Some(r) = res.get_mut::<Renderer>() {
                r.set_hover(self.hover);
                r.select(self.selection);
                r.set_highlight(&self.highlight);
                r.set_selection_set(&self.marked);
                r.prepare(
                    self.size_px,
                    self.scene.render_scene(),
                    &self.camera,
                    &self.theme,
                );
            }
            Vec::new()
        }

        fn paint(
            &self,
            info: egui::PaintCallbackInfo,
            pass: &mut egui_wgpu::wgpu::RenderPass<'static>,
            res: &egui_wgpu::CallbackResources,
        ) {
            if let Some(r) = res.get::<Renderer>() {
                // the host pass covers the whole window: restrict to the canvas rect
                let v = info.viewport_in_pixels();
                pass.set_viewport(
                    v.left_px as f32,
                    v.top_px as f32,
                    v.width_px as f32,
                    v.height_px as f32,
                    0.0,
                    1.0,
                );
                r.paint(pass);
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PickFor {
        Hover,
        Click,
        /// Click with Ctrl or Shift held.
        Toggle,
        DoubleClick,
        /// Secondary click.
        Context,
    }

    /// What the last painted frame showed besides the camera.
    #[derive(PartialEq)]
    struct Painted {
        key: crate::view::ViewKey,
        hover: Option<Id>,
        selection: Option<Id>,
        highlight: usize,
        marked: Vec<Id>,
        theme: Theme,
    }

    /// wgpu renderer (rtlv-render) embedded through an egui paint callback.
    pub struct RenderCanvas {
        /// `None`: headless (camera and input behave the same, nothing is drawn or picked).
        state: Option<egui_wgpu::RenderState>,
        view: View,
        theme: Theme,
        selection: Option<Id>,
        highlight: HashSet<Id>,
        marked: HashSet<Id>,
        /// Screen rectangle of the canvas in the last frame.
        area: egui::Rect,
        hover: Option<Id>,
        pending_pick: Option<(PickHandle, PickFor)>,
        gate: HoverGate,
        painted: Option<Painted>,
        stats: String,
    }

    impl RenderCanvas {
        /// `None` if eframe was not started with the wgpu backend.
        pub fn new(cc: &eframe::CreationContext<'_>) -> Option<RenderCanvas> {
            let state = cc.wgpu_render_state.clone()?;
            let r = Renderer::with_device(
                Arc::new(state.device.clone()),
                Arc::new(state.queue.clone()),
                state.target_format,
            );
            state.renderer.write().callback_resources.insert(r);
            Some(Self::with_state(Some(state)))
        }

        /// The real camera and input handling without a GPU (tests).
        pub fn headless() -> RenderCanvas {
            Self::with_state(None)
        }

        fn with_state(state: Option<egui_wgpu::RenderState>) -> RenderCanvas {
            RenderCanvas {
                state,
                view: View::default(),
                theme: Theme::dark(),
                selection: None,
                highlight: HashSet::new(),
                marked: HashSet::new(),
                area: egui::Rect::NOTHING,
                hover: None,
                pending_pick: None,
                gate: HoverGate::default(),
                painted: None,
                stats: String::new(),
            }
        }

        /// Everything that refers to the ids of the scene being replaced.
        fn forget_ids(&mut self) {
            self.hover = None;
            self.selection = None;
            self.highlight.clear();
            self.marked.clear();
            // an outstanding pick refers to the ids of the old scene
            self.pending_pick = None;
        }

        /// Resolve the outstanding pick and issue the next one.
        fn pick(
            &mut self,
            ui: &egui::Ui,
            rect: egui::Rect,
            resp: &egui::Response,
        ) -> Vec<CanvasEvent> {
            let mut events = Vec::new();
            let Some(state) = self.state.clone() else {
                return events;
            };
            if let Some((mut h, why)) = self.pending_pick.take() {
                match h.try_get() {
                    None => self.pending_pick = Some((h, why)),
                    Some(id) => match (why, id) {
                        (PickFor::Hover, id) => self.hover = id,
                        (PickFor::Click, Some(id)) => events.push(CanvasEvent::Click(id)),
                        (PickFor::DoubleClick, Some(id)) => {
                            events.push(CanvasEvent::DoubleClick(id))
                        }
                        (PickFor::DoubleClick, None) => self.view.command(CanvasCmd::Fit),
                        (PickFor::Click, None) => events.push(CanvasEvent::Background),
                        (PickFor::Toggle, Some(id)) => events.push(CanvasEvent::Toggle(id)),
                        (PickFor::Toggle, None) => {}
                        (PickFor::Context, id) => events.push(CanvasEvent::Context(id)),
                    },
                }
            }
            let ppp = ui.ctx().pixels_per_point();
            let to_px = |p: egui::Pos2| ((p - rect.min) * ppp).to_pos2();
            let held = ui.input(|i| i.modifiers);
            let clicked = if resp.clicked() && (held.shift || held.ctrl || held.command) {
                Some(PickFor::Toggle)
            } else if resp.double_clicked() {
                Some(PickFor::DoubleClick)
            } else if resp.clicked() {
                Some(PickFor::Click)
            } else if resp.secondary_clicked() {
                Some(PickFor::Context)
            } else {
                None
            };
            let Some(key) = self.view.key() else {
                return events;
            };
            let moving = self.view.is_animating() || resp.dragged();
            let gate = self.gate.step(
                resp.hover_pos().map(|p| {
                    let p = to_px(p);
                    [p.x, p.y]
                }),
                key,
                moving,
            );
            if resp.hover_pos().is_none() {
                self.hover = None;
            }
            let request = match clicked {
                // a click supersedes whatever hover request is in flight
                Some(why) => resp.interact_pointer_pos().map(|p| (to_px(p), why)),
                None if self.pending_pick.is_none() && gate == Gate::Pick => {
                    resp.hover_pos().map(|p| (to_px(p), PickFor::Hover))
                }
                None => None,
            };
            if clicked.is_none() && gate == Gate::Pick && self.pending_pick.is_some() {
                self.gate.forget();
            }
            if let Some((p, why)) = request
                && let Some(r) = state
                    .renderer
                    .write()
                    .callback_resources
                    .get_mut::<Renderer>()
            {
                self.pending_pick = Some((r.pick_async(p.x, p.y), why));
            }
            if self.pending_pick.is_some() || gate == Gate::Settle {
                ui.ctx().request_repaint();
            }
            events
        }

        /// Clicks without a GPU: resolved on the CPU, in the same frame.
        fn pick_cpu(&mut self, ui: &egui::Ui, resp: &egui::Response) -> Vec<CanvasEvent> {
            let mut events = Vec::new();
            self.hover = resp
                .hover_pos()
                .filter(|_| !resp.dragged())
                .and_then(|p| self.hit(ui, p));
            if !resp.clicked() && !resp.secondary_clicked() {
                return events;
            }
            let Some(p) = resp.interact_pointer_pos() else {
                return events;
            };
            if self.view.camera().is_none() {
                return events;
            }
            let hit = self.hit(ui, p);
            let held = ui.input(|i| i.modifiers);
            if resp.secondary_clicked() {
                events.push(CanvasEvent::Context(hit));
            } else if held.shift || held.ctrl || held.command {
                events.extend(hit.map(CanvasEvent::Toggle));
            } else if resp.double_clicked() {
                match hit {
                    Some(id) => events.push(CanvasEvent::DoubleClick(id)),
                    None => self.view.command(CanvasCmd::Fit),
                }
            } else {
                events.push(hit.map_or(CanvasEvent::Background, CanvasEvent::Click));
            }
            events
        }

        /// The item at the screen position `p`, found on the CPU.
        fn hit(&self, ui: &egui::Ui, p: egui::Pos2) -> Option<Id> {
            let ppp = ui.ctx().pixels_per_point();
            let (sc, cam) = (self.view.scene()?, self.view.camera()?);
            let px = (p - self.area.min) * ppp;
            pick_at(
                sc,
                cam.unproject(glam::Vec2::new(px.x, px.y)),
                3.0 * ppp / cam.zoom,
            )
        }

        /// Is the pointer over something that can be dragged?
        fn over_movable(&self, ui: &egui::Ui, resp: &egui::Response) -> bool {
            let ppp = ui.ctx().pixels_per_point();
            let (Some(p), Some(sc), Some(cam)) =
                (resp.hover_pos(), self.view.scene(), self.view.camera())
            else {
                return false;
            };
            let px = (p - self.area.min) * ppp;
            movable_at(sc, cam.unproject(glam::Vec2::new(px.x, px.y))).is_some()
        }
    }

    impl CanvasBackend for RenderCanvas {
        fn set_scene(&mut self, scene: Shown) {
            self.forget_ids();
            self.view.set_scene(scene);
        }
        fn update_scene(&mut self, scene: Shown, frame: Option<&Target>) {
            self.forget_ids();
            self.view.update_scene(scene, frame);
        }
        fn mark_new(&mut self, ids: HashSet<Id>) {
            let (Some(state), Some(scene)) = (&self.state, self.view.scene()) else {
                return;
            };
            if let Some(r) = state
                .renderer
                .write()
                .callback_resources
                .get_mut::<Renderer>()
            {
                if ids.is_empty() {
                    r.clear_new_marker();
                } else {
                    r.set_new_marker(scene.render_scene(), &ids);
                }
            }
        }
        fn frame(&mut self, target: &Target) {
            self.view.frame(target);
        }
        fn set_highlight(&mut self, ids: HashSet<Id>) {
            self.highlight = ids;
        }
        fn set_selection(&mut self, id: Option<Id>) {
            self.selection = id;
        }
        fn set_marked(&mut self, ids: HashSet<Id>) {
            self.marked = ids;
        }
        fn set_enterable(&mut self, ids: HashSet<Id>) {
            self.view.set_enterable(ids);
        }
        fn screen_rect(&self, world: [f32; 4]) -> Option<egui::Rect> {
            let cam = self.view.camera()?;
            let ppp = cam.pixels_per_point();
            let at = |x: f32, y: f32| {
                let p = cam.project(glam::Vec2::new(x, y)) / ppp;
                self.area.min + egui::vec2(p.x, p.y)
            };
            Some(egui::Rect::from_two_pos(
                at(world[0], world[1]),
                at(world[0] + world[2], world[1] + world[3]),
            ))
        }
        fn shown_scene(&self) -> Option<Shown> {
            self.view.scene().cloned()
        }
        fn set_theme(&mut self, theme: &Theme) {
            self.theme = theme.clone();
        }
        fn fly_to(&mut self, id: Id) {
            self.view.fly_to(id);
        }
        fn reveal(&mut self, id: Id) {
            self.view.reveal(id);
        }
        fn is_dragging(&self) -> bool {
            self.view.is_dragging()
        }
        fn hovered(&self) -> Option<Id> {
            self.hover
        }
        fn command(&mut self, cmd: CanvasCmd) {
            self.view.command(cmd);
        }
        fn view_info(&self) -> Option<ViewInfo> {
            self.view.info()
        }
        fn show(&mut self, ui: &mut egui::Ui) -> Vec<CanvasEvent> {
            let (rect, resp) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            self.area = rect;
            let mut events = self.view.interact(ui, rect, &resp);
            if self.view.band().is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            } else if resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if self.over_movable(ui, &resp) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            } else if self.hover.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if self.state.is_some() {
                events.extend(self.pick(ui, rect, &resp));
            } else {
                events.extend(self.pick_cpu(ui, &resp));
            }
            let (Some(scene), Some(camera), Some(key)) = (
                self.view.scene().cloned(),
                self.view.camera().cloned(),
                self.view.key(),
            ) else {
                return events;
            };
            // anything that changed since the last frame starts a fade or morph in the renderer,
            // which only reports itself on the following frame
            let painted = Painted {
                key,
                hover: self.hover,
                selection: self.selection,
                highlight: self.highlight.len(),
                marked: {
                    let mut m: Vec<Id> = self.marked.iter().copied().collect();
                    m.sort();
                    m
                },
                theme: self.theme.clone(),
            };
            if self.painted.as_ref() != Some(&painted) {
                self.painted = Some(painted);
                ui.ctx().request_repaint();
            }
            let band = self
                .view
                .band()
                .and_then(|[a, b]| self.screen_rect([a.x, a.y, b.x - a.x, b.y - a.y]));
            let paint_band = |ui: &egui::Ui| {
                if let Some(r) = band {
                    let c = crate::theme::color(self.theme.select);
                    ui.painter_at(rect).rect(
                        r,
                        0.0,
                        c.gamma_multiply(0.14),
                        egui::Stroke::new(1.2, c),
                        egui::StrokeKind::Inside,
                    );
                }
            };
            let Some(state) = &self.state else {
                paint_band(ui);
                return events;
            };
            let size = self.view.size_px();
            ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                rect,
                Frame {
                    scene,
                    camera,
                    theme: self.theme.clone(),
                    size_px: (size[0], size[1]),
                    hover: self.hover,
                    selection: self.selection,
                    highlight: self.highlight.clone(),
                    marked: self.marked.clone(),
                },
            ));
            paint_band(ui);
            if let Some(r) = state.renderer.read().callback_resources.get::<Renderer>() {
                if r.is_animating() {
                    ui.ctx().request_repaint(); // scene swap or hover fade in progress
                }
                let s = r.stats();
                self.stats = format!(
                    "{:.1} ms cpu · {} prims · {} draws",
                    s.cpu_ms, s.visible_prims, s.draw_calls
                );
            }
            events
        }
        fn hud(&self) -> String {
            self.stats.clone()
        }
    }
}

/// The app's canvas: while the testbench view is shown, what the RTL code paths tell the
/// canvas about their (hidden) module scene is dropped; the testbench view talks to the canvas
/// itself through [`Gated::tb`]. Camera commands, drawing and queries always pass.
pub struct Gated {
    inner: Box<dyn CanvasBackend>,
    muted: bool,
}

impl Gated {
    pub fn new(inner: Box<dyn CanvasBackend>) -> Gated {
        Gated {
            inner,
            muted: false,
        }
    }
    /// Drop RTL scene updates (the testbench view is shown).
    pub fn mute(&mut self, on: bool) {
        self.muted = on;
    }
    pub fn is_muted(&self) -> bool {
        self.muted
    }
    /// The canvas itself, for the testbench view.
    pub fn tb(&mut self) -> &mut dyn CanvasBackend {
        &mut *self.inner
    }
}

impl CanvasBackend for Gated {
    fn set_scene(&mut self, scene: Shown) {
        if !self.muted {
            self.inner.set_scene(scene);
        }
    }
    fn update_scene(&mut self, scene: Shown, frame: Option<&Target>) {
        if !self.muted {
            self.inner.update_scene(scene, frame);
        }
    }
    fn mark_new(&mut self, ids: HashSet<Id>) {
        if !self.muted {
            self.inner.mark_new(ids);
        }
    }
    fn frame(&mut self, target: &Target) {
        if !self.muted {
            self.inner.frame(target);
        }
    }
    fn set_selection(&mut self, id: Option<Id>) {
        if !self.muted {
            self.inner.set_selection(id);
        }
    }
    fn set_theme(&mut self, theme: &Theme) {
        self.inner.set_theme(theme);
    }
    fn fly_to(&mut self, id: Id) {
        if !self.muted {
            self.inner.fly_to(id);
        }
    }
    fn reveal(&mut self, id: Id) {
        if !self.muted {
            self.inner.reveal(id);
        }
    }
    fn set_highlight(&mut self, ids: HashSet<Id>) {
        if !self.muted {
            self.inner.set_highlight(ids);
        }
    }
    fn set_marked(&mut self, ids: HashSet<Id>) {
        if !self.muted {
            self.inner.set_marked(ids);
        }
    }
    fn set_enterable(&mut self, ids: HashSet<Id>) {
        if !self.muted {
            self.inner.set_enterable(ids);
        }
    }
    fn screen_rect(&self, world: [f32; 4]) -> Option<egui::Rect> {
        self.inner.screen_rect(world)
    }
    fn shown_scene(&self) -> Option<Shown> {
        self.inner.shown_scene()
    }
    fn hovered(&self) -> Option<Id> {
        self.inner.hovered()
    }
    fn is_dragging(&self) -> bool {
        self.inner.is_dragging()
    }
    fn command(&mut self, cmd: CanvasCmd) {
        self.inner.command(cmd);
    }
    fn show(&mut self, ui: &mut egui::Ui) -> Vec<CanvasEvent> {
        self.inner.show(ui)
    }
    fn hud(&self) -> String {
        self.inner.hud()
    }
    fn view_info(&self) -> Option<ViewInfo> {
        self.inner.view_info()
    }
}
