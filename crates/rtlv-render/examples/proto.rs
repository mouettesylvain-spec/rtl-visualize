//! Interactive prototype: `cargo run -p rtlv-render --example proto [-- --stress] [--novsync] [--frames N]`
//!
//! Wheel = zoom to cursor, drag = pan, click = select, double-click / Enter = dive into the
//! selection, Backspace = up, 1/2/3 = force far/mid/near LOD (0 = automatic), T = toggle theme,
//! F = fit focus, Esc = quit.

use glam::Vec2;
use rtlv_render::demo::{self, DemoConfig};
use rtlv_render::{Camera, Id, Lod, Renderer, Scene, Theme, ThemeTransition};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

struct App {
    stress: bool,
    vsync: bool,
    max_frames: Option<u64>,
    frames: u64,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    scene: Scene,
    camera: Camera,
    theme: ThemeTransition,
    cursor: Vec2,
    drag_from: Option<Vec2>,
    press_at: Vec2,
    moved: bool,
    hover_dirty: bool,
    last_click: Option<(Instant, Vec2)>,
    last_frame: Instant,
    ema_ms: f32,
    forced: Option<Lod>,
}

impl App {
    fn new(stress: bool, vsync: bool, max_frames: Option<u64>) -> App {
        let cfg = if stress {
            DemoConfig::stress()
        } else {
            DemoConfig::standard()
        };
        let t = Instant::now();
        let scene = demo::build(&cfg);
        eprintln!(
            "scene: {} modules, {} instances, built in {:?}",
            scene.modules.len(),
            scene.instance_count(),
            t.elapsed()
        );
        let camera = Camera::new(&scene, [1280.0, 800.0]);
        App {
            stress,
            vsync,
            max_frames,
            frames: 0,
            window: None,
            renderer: None,
            scene,
            camera,
            theme: ThemeTransition::new(Theme::dark()),
            cursor: Vec2::ZERO,
            drag_from: None,
            press_at: Vec2::ZERO,
            moved: false,
            hover_dirty: true,
            last_click: None,
            last_frame: Instant::now(),
            ema_ms: 16.0,
            forced: None,
        }
    }

    fn sync_options(&mut self) {
        if let Some(r) = &mut self.renderer {
            r.options.forced_lod = self
                .forced
                .or(if self.stress { Some(Lod::Near) } else { None });
            r.options.show_all = self.stress;
        }
    }

    fn dive_selected(&mut self) {
        if let Some(id) = self.renderer.as_ref().and_then(|r| r.selection()) {
            self.camera.dive_to(&self.scene, id);
        }
    }

    fn click(&mut self) {
        let Some(r) = &mut self.renderer else { return };
        let id = r.pick(self.cursor.x, self.cursor.y);
        r.select(id);
        let now = Instant::now();
        let double = self.last_click.is_some_and(|(t, p)| {
            now.duration_since(t) < Duration::from_millis(350) && (p - self.cursor).length() < 6.0
        });
        self.last_click = Some((now, self.cursor));
        if double {
            self.dive_selected();
        }
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, key: &Key) {
        match key {
            Key::Named(NamedKey::Escape) => event_loop.exit(),
            Key::Named(NamedKey::Backspace) => {
                self.camera.up(&self.scene);
            }
            Key::Named(NamedKey::Enter) => self.dive_selected(),
            Key::Character(c) => match c.as_str() {
                "t" | "T" => self.theme.toggle(),
                "f" | "F" => self.camera.fit(&self.scene),
                "0" => self.forced = None,
                "1" => self.forced = Some(Lod::Far),
                "2" => self.forced = Some(Lod::Mid),
                "3" => self.forced = Some(Lod::Near),
                _ => {}
            },
            _ => {}
        }
        self.sync_options();
    }

    fn redraw(&mut self) {
        let (Some(window), Some(renderer)) = (self.window.clone(), self.renderer.as_mut()) else {
            return;
        };
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.ema_ms += (dt * 1000.0 - self.ema_ms) * 0.1;

        self.camera.update(dt);
        if self.drag_from.is_none() {
            self.camera.auto_focus(&self.scene, self.cursor);
        }
        self.theme.update(dt);
        if self.hover_dirty {
            let id = renderer.pick(self.cursor.x, self.cursor.y);
            renderer.set_hover(id);
            self.hover_dirty = false;
        }
        let st = renderer.stats();
        let sel = renderer
            .selection()
            .and_then(|i: Id| self.scene.item(i))
            .map(|i| i.name.clone())
            .unwrap_or_default();
        let lod = self.forced.map_or_else(
            || {
                format!(
                    "{:?}",
                    rtlv_render::frame::compute(&self.scene, &self.camera, &renderer.options)
                        .focus_lod
                )
            },
            |l| format!("{l:?}!"),
        );
        renderer.options.hud = format!(
            "{:.1} MS {:.0} FPS  PRIM {}  DRAWS {}  LOD {}  LAYER {:.2}  SEL {}",
            self.ema_ms,
            1000.0 / self.ema_ms.max(0.01),
            st.visible_prims,
            st.draw_calls,
            lod,
            self.camera.front_layer(),
            sel
        );
        if let Err(e) = renderer.render(&self.scene, &self.camera, &self.theme.current()) {
            eprintln!("render error: {e}");
        }
        self.frames += 1;
        window.set_title(&format!(
            "rtlv proto - {:.1} ms - {}",
            self.ema_ms, renderer.adapter_info
        ));
        window.request_redraw();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("rtlv proto")
            .with_inner_size(LogicalSize::new(1280.0, 800.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("window"));
        match Renderer::new_with(window.clone(), self.vsync) {
            Ok(r) => {
                eprintln!("adapter: {}", r.adapter_info);
                let (w, h) = r.size();
                self.camera.resize(w as f32, h as f32);
                // Re-fit now that the real size is known.
                self.camera = Camera::new(&self.scene, [w as f32, h as f32]);
                self.renderer = Some(r);
                self.sync_options();
            }
            Err(e) => {
                eprintln!("failed to create renderer: {e}");
                event_loop.exit();
                return;
            }
        }
        window.request_redraw();
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(r) = &mut self.renderer {
                    r.resize(size.width, size.height);
                }
                self.camera.resize(size.width as f32, size.height as f32);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let p = Vec2::new(position.x as f32, position.y as f32);
                if let Some(from) = self.drag_from {
                    self.camera.pan_px(from, p);
                    self.drag_from = Some(p);
                    if (p - self.press_at).length() > 3.0 {
                        self.moved = true;
                    }
                } else {
                    self.hover_dirty = true;
                }
                self.cursor = p;
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.drag_from = Some(self.cursor);
                    self.press_at = self.cursor;
                    self.moved = false;
                }
                ElementState::Released => {
                    self.drag_from = None;
                    if !self.moved {
                        self.click();
                    }
                    self.hover_dirty = true;
                }
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 50.0,
                };
                self.camera.zoom_at(self.cursor, 1.15f32.powf(dy));
                self.camera.auto_focus(&self.scene, self.cursor);
                self.hover_dirty = true;
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                self.key(event_loop, &event.logical_key);
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                if self.max_frames.is_some_and(|m| self.frames >= m) {
                    eprintln!("average frame time over last frames: {:.2} ms", self.ema_ms);
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let stress = args.iter().any(|a| a == "--stress");
    let vsync = !args.iter().any(|a| a == "--novsync");
    let max_frames = args
        .iter()
        .position(|a| a == "--frames")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse().ok());
    let event_loop = match EventLoop::new() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("cannot create a window event loop (no display?): {e}");
            std::process::exit(1);
        }
    };
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new(stress, vsync, max_frames);
    event_loop.run_app(&mut app).expect("run");
}
