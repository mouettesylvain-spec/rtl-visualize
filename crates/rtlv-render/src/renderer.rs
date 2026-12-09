//! wgpu renderer. Instanced draws per visible layer: wires, rounded rects, label pills, glyphs;
//! layers back to front so translucency composes correctly. A background dot grid, and during a
//! scene hand-over the previous scene, are drawn first. Picking renders the same instances into
//! an `R32Uint` id texture, scissored to a single pixel. Text is laid out on the CPU each frame
//! (see [`crate::labels`]) with glyphs rasterised at their exact on-screen size.

use crate::camera::Camera;
use crate::frame::{self, FrameOptions, FrameParams};
use crate::labels::{self, Label};
use crate::marker::{self, Marked};
use crate::morph::{self, Snapshot};
use crate::scene::{EdgeInst, Id, LayerRanges, RectInst, Scene, TextRun, paint, style};
use crate::text::{ATLAS_SIZE, Face, GlyphCache, Quad};
use crate::theme::{Rgba, Theme};
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    viewport: [f32; 4],
    cam: [f32; 4],
    layer: [f32; 4],
    ids: [u32; 4],
    anim: [f32; 4],
    bg: [f32; 4],
    surface: [f32; 4],
    surface_alt: [f32; 4],
    border: [f32; 4],
    frame: [f32; 4],
    grid: [f32; 4],
    shadow: [f32; 4],
    text: [f32; 4],
    text_dim: [f32; 4],
    wire: [f32; 4],
    select: [f32; 4],
    hover: [f32; 4],
    hilite: [f32; 4],
    fog: [f32; 4],
    accent: [[f32; 4]; 8],
    bundle: [[f32; 4]; 4],
    tb: [[f32; 4]; 10],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphGpu {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    /// x: slant (px of shift per px above the baseline, 0 = upright), y: baseline y.
    slant: [f32; 4],
}

/// Shear of synthetic italics.
const ITALIC_SLANT: f32 = 0.2;

const PICK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
/// Hover / selection fade, seconds.
const STATE_FADE: f32 = 0.13;
/// Hover intensity on the first frame (visible even without follow-up repaints).
const STATE_START: f32 = 0.3;
/// Base spacing of the dot grid in world units and its minimum on-screen spacing (logical px).
const GRID_WORLD: f64 = 24.0;
const GRID_MIN_PX: f64 = 22.0;

/// Vertex buffer that grows on demand.
struct Grow {
    buf: wgpu::Buffer,
    cap: u64,
}

fn vertex_buffer(device: &wgpu::Device, cap: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: cap,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Grow {
    fn new(device: &wgpu::Device) -> Grow {
        Grow {
            buf: vertex_buffer(device, 256),
            cap: 256,
        }
    }
    fn write<T: Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[T]) {
        let bytes: &[u8] = bytemuck::cast_slice(data);
        let len = bytes.len() as u64;
        if len > self.cap {
            self.cap = len.next_power_of_two();
            self.buf = vertex_buffer(device, self.cap);
        }
        if len > 0 {
            queue.write_buffer(&self.buf, 0, bytes);
        }
    }
}

fn storage_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("storage"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// GPU state of one drawn scene (the current one, or the one being handed over from).
struct View {
    globals: wgpu::Buffer,
    params: wgpu::Buffer,
    params_cap: usize,
    hl: wgpu::Buffer,
    hl_words: usize,
    bind: Option<wgpu::BindGroup>,
    rects: Grow,
    edges: Grow,
    /// Generation held by `rects`/`edges` (0 = blended or empty).
    generation: u64,
    ranges: LayerRanges,
    backdrop: Grow,
    backdrop_n: u32,
    pills: Grow,
    pill_ranges: Vec<Range<u32>>,
    glyphs: Grow,
    glyph_ranges: Vec<Range<u32>>,
    hud: Range<u32>,
    /// "New" marker overlay (current scene only): rects, and its glyphs in `glyphs`.
    marks: Grow,
    marks_n: u32,
    mark_glyphs: Range<u32>,
    layers: Vec<u32>,
    /// Rubber-band rectangle (current scene only).
    band: Grow,
    band_n: u32,
}

impl View {
    fn new(device: &wgpu::Device) -> View {
        View {
            globals: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("globals"),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            params: storage_buffer(device, 64 * 16),
            params_cap: 64,
            hl: storage_buffer(device, 64),
            hl_words: 16,
            bind: None,
            rects: Grow::new(device),
            edges: Grow::new(device),
            generation: 0,
            ranges: LayerRanges::default(),
            backdrop: Grow::new(device),
            backdrop_n: 0,
            pills: Grow::new(device),
            pill_ranges: Vec::new(),
            glyphs: Grow::new(device),
            glyph_ranges: Vec::new(),
            hud: 0..0,
            marks: Grow::new(device),
            marks_n: 0,
            mark_glyphs: 0..0,
            layers: Vec::new(),
            band: Grow::new(device),
            band_n: 0,
        }
    }
}

/// Screen-space instances derived from the visible labels.
#[derive(Default)]
struct Overlay {
    pills: Vec<RectInst>,
    pill_ranges: Vec<Range<u32>>,
    glyphs: Vec<GlyphGpu>,
    glyph_ranges: Vec<Range<u32>>,
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3],
    ]
}

/// sRGB colour of a text / paint token.
fn token_color(theme: &Theme, token: u32) -> Rgba {
    match token {
        t if t >= paint::TB_KIND => theme.tb_kind[((t - paint::TB_KIND) % 10) as usize],
        t if t >= paint::ACCENT => theme.accent[((t - paint::ACCENT) % 8) as usize],
        t if t >= paint::BUNDLE => theme.bundle_accents[((t - paint::BUNDLE) % 4) as usize],
        paint::TEXT_DIM => theme.text_dim,
        paint::WIRE | paint::HOLLOW => theme.wire,
        _ => theme.text,
    }
}

fn overlay(
    cache: &mut GlyphCache,
    runs: &[TextRun],
    labels: &[Label],
    n_layers: usize,
    cam: &Camera,
    color: impl Fn(&TextRun, f32) -> Rgba,
) -> Option<Overlay> {
    let mut o = Overlay::default();
    let mut quads: Vec<Quad> = Vec::new();
    let view = [cam.viewport.x, cam.viewport.y];
    let mut i = 0;
    for layer in 0..n_layers as u32 {
        let (p0, g0) = (o.pills.len() as u32, o.glyphs.len() as u32);
        while i < labels.len() && labels[i].layer <= layer {
            let l = &labels[i];
            i += 1;
            let t = &runs[l.run];
            if let Some(r) = l.pill {
                o.pills.push(RectInst {
                    rect: r,
                    radius: r[3] * 0.5,
                    layer: layer as f32,
                    kind: morph::with_alpha(0.0, l.alpha),
                    accent: t.color as f32,
                    id: t.id,
                    style: style::SCREEN + style::CHIP,
                    ..Default::default()
                });
            }
            quads.clear();
            let shown = l.text.as_deref().unwrap_or(&t.text);
            if !cache.layout(t.face, shown, l.px, l.origin, view, &mut quads) {
                return None;
            }
            let c = color(t, l.fog);
            let slant = if t.italic { ITALIC_SLANT } else { 0.0 };
            o.glyphs.extend(quads.iter().map(|q| GlyphGpu {
                rect: q.rect,
                uv: q.uv,
                color: [c[0], c[1], c[2], c[3] * l.alpha],
                slant: [slant, l.origin[1].round(), 0.0, 0.0],
            }));
        }
        o.pill_ranges.push(p0..o.pills.len() as u32);
        o.glyph_ranges.push(g0..o.glyphs.len() as u32);
    }
    Some(o)
}

/// Dots of the background grid, anchored to absolute world coordinates. The spacing doubles /
/// halves with zoom; the finer level fades in.
fn grid_dots(cam: &Camera) -> Vec<RectInst> {
    let ppp = cam.pixels_per_point() as f64;
    let zoom = cam.zoom as f64;
    if zoom <= 0.0 || zoom.is_nan() {
        return Vec::new();
    }
    let level = (GRID_MIN_PX * ppp / (GRID_WORLD * zoom)).log2().ceil();
    let step = GRID_WORLD * level.exp2();
    let px = step * zoom;
    // 0 right after a level switch, 1 just before the next finer one appears
    let fine = ((px / (GRID_MIN_PX * ppp) - 1.0).clamp(0.0, 1.0)) as f32;
    let t = cam.world_target();
    let (w, h) = (cam.viewport.x as f64, cam.viewport.y as f64);
    let first = |c: f64, half: f64| ((c - half / zoom) / step).floor() as i64;
    let (x0, y0) = (first(t[0], w * 0.5), first(t[1], h * 0.5));
    let (nx, ny) = ((w / px) as i64 + 2, (h / px) as i64 + 2);
    let r = (1.15 * ppp) as f32;
    let mut out = Vec::new();
    for j in y0..y0 + ny.min(400) {
        for i in x0..x0 + nx.min(600) {
            let major = i.rem_euclid(2) == 0 && j.rem_euclid(2) == 0;
            let a = if major { 1.0 } else { 0.25 + 0.75 * fine };
            let sx = ((i as f64 * step - t[0]) * zoom + w * 0.5) as f32;
            let sy = ((j as f64 * step - t[1]) * zoom + h * 0.5) as f32;
            out.push(RectInst {
                rect: [sx - r, sy - r, 2.0 * r, 2.0 * r],
                radius: r,
                kind: morph::with_alpha(0.0, a),
                accent: 4.0,
                style: style::SCREEN + style::SWATCH,
                ..Default::default()
            });
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    /// Instances with non-negligible LOD weight inside the viewport.
    pub visible_prims: u64,
    pub draw_calls: u32,
    /// CPU time spent in `render`/`render_to`/`prepare` (encode + submit), milliseconds.
    pub cpu_ms: f32,
}

/// Animated hover / selection state.
#[derive(Default)]
struct Fade {
    now: Option<Id>,
    prev: Option<Id>,
    since: Option<Instant>,
}

impl Fade {
    fn set(&mut self, id: Option<Id>) -> bool {
        if id == self.now {
            return false;
        }
        self.prev = self.now;
        self.now = id;
        self.since = Some(Instant::now());
        true
    }
    /// (intensity of the current item, of the previous one, still changing)
    fn values(&self, animate: bool) -> (f32, f32, bool) {
        let t = match self.since {
            Some(s) if animate => (s.elapsed().as_secs_f32() / STATE_FADE).min(1.0),
            _ => 1.0,
        };
        let e = morph::ease(t);
        let prev = if self.prev.is_some() { 1.0 - e } else { 0.0 };
        (STATE_START + (1.0 - STATE_START) * e, prev, t < 1.0)
    }
}

pub struct Renderer {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    offscreen: Option<wgpu::Texture>,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    cache: GlyphCache,
    rect_pipe: wgpu::RenderPipeline,
    edge_pipe: wgpu::RenderPipeline,
    glyph_pipe: wgpu::RenderPipeline,
    rect_pick: wgpu::RenderPipeline,
    edge_pick: wgpu::RenderPipeline,
    main: View,
    ghost: View,
    ghost_on: bool,
    /// The scene of the last frame, and the one before it while a hand-over runs.
    last: Option<Arc<Scene>>,
    previous: Option<Arc<Scene>>,
    pick_tex: wgpu::Texture,
    pick_view: wgpu::TextureView,
    hover: Fade,
    selected: Fade,
    state_pending: bool,
    highlight: HashSet<Id>,
    marked: HashSet<Id>,
    rubber_band: Option<[f32; 4]>,
    flow: bool,
    started: Instant,
    seen: Option<Snapshot>,
    trans: Option<(Snapshot, Instant)>,
    /// Camera shift taken back during the running morph (a held item).
    trans_hold: Vec2,
    /// Last camera hold used, so that none applies twice.
    used_hold: u64,
    new_mark: Option<(Marked, Instant)>,
    mark_pin: Option<f32>,
    transitions: bool,
    trans_pin: Option<f32>,
    /// Per-frame display options (forced LOD, stress mode, HUD text).
    pub options: FrameOptions,
    stats: FrameStats,
    pub adapter_info: String,
}

fn rect_layout() -> wgpu::VertexBufferLayout<'static> {
    const A: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Uint32x3, 3 => Float32];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<RectInst>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &A,
    }
}

fn edge_layout() -> wgpu::VertexBufferLayout<'static> {
    const A: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Uint32x3, 3 => Float32x3];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<EdgeInst>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &A,
    }
}

fn glyph_layout() -> wgpu::VertexBufferLayout<'static> {
    const A: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4
    ];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<GlyphGpu>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &A,
    }
}

fn make_pick_target(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pick"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: PICK_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn convert_color(format: wgpu::TextureFormat, c: Rgba) -> Rgba {
    if format.is_srgb() {
        let l = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        [l(c[0]), l(c[1]), l(c[2]), c[3]]
    } else {
        c
    }
}

/// Scales the layer alpha used for label placement.
fn fade_labels(fp: &mut FrameParams, alpha: f32) {
    for p in &mut fp.params {
        p[0] *= alpha;
    }
}

/// Layers that need drawing.
fn visible_layers(fp: &FrameParams, n_layers: usize, blended: bool) -> Vec<u32> {
    (0..n_layers as u32)
        // while morphing, old and new items may live on any layer
        .filter(|&l| blended || fp.layer_visible.get(l as usize).copied().unwrap_or(false))
        .collect()
}

/// Result of [`Renderer::pick_async`]. wgpu completes the readback when the device is polled
/// (`try_get` does that for you). Poll with [`PickHandle::try_get`] each frame, `.await` it,
/// or block with [`PickHandle::wait`].
pub struct PickHandle {
    device: Arc<wgpu::Device>,
    buf: Option<wgpu::Buffer>,
    shared: Arc<Mutex<PickShared>>,
}

#[derive(Default)]
struct PickShared {
    done: Option<Option<Id>>,
    mapped: Option<bool>,
    waker: Option<std::task::Waker>,
}

impl PickHandle {
    fn ready(device: Arc<wgpu::Device>, id: Option<Id>) -> PickHandle {
        PickHandle {
            device,
            buf: None,
            shared: Arc::new(Mutex::new(PickShared {
                done: Some(id),
                ..Default::default()
            })),
        }
    }

    fn start(device: Arc<wgpu::Device>, buf: wgpu::Buffer) -> PickHandle {
        let shared = Arc::new(Mutex::new(PickShared::default()));
        let sh = shared.clone();
        buf.slice(..4).map_async(wgpu::MapMode::Read, move |r| {
            let mut g = sh.lock().unwrap();
            g.mapped = Some(r.is_ok());
            if let Some(w) = g.waker.take() {
                w.wake();
            }
        });
        PickHandle {
            device,
            buf: Some(buf),
            shared,
        }
    }

    /// `None` while the GPU has not finished; `Some(None)` = nothing under the pixel.
    pub fn try_get(&mut self) -> Option<Option<Id>> {
        if let Some(d) = self.shared.lock().unwrap().done {
            return Some(d);
        }
        self.device.poll(wgpu::Maintain::Poll);
        let mapped = self.shared.lock().unwrap().mapped?;
        let id = if mapped {
            let buf = self.buf.as_ref()?;
            let id = {
                let d = buf.slice(..4).get_mapped_range();
                u32::from_ne_bytes([d[0], d[1], d[2], d[3]])
            };
            buf.unmap();
            (id != 0).then_some(Id(id))
        } else {
            None
        };
        self.shared.lock().unwrap().done = Some(id);
        Some(id)
    }

    /// Blocks until the result is available.
    pub fn wait(mut self) -> Option<Id> {
        loop {
            if let Some(r) = self.try_get() {
                return r;
            }
            self.device.poll(wgpu::Maintain::Wait);
        }
    }
}

impl std::future::Future for PickHandle {
    type Output = Option<Id>;
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Id>> {
        if let Some(r) = self.try_get() {
            return std::task::Poll::Ready(r);
        }
        // wgpu only completes maps when the device is polled, so ask to be polled again (each
        // poll drives the device); executors that park would otherwise never be woken.
        self.shared.lock().unwrap().waker = Some(cx.waker().clone());
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    }
}

impl Renderer {
    /// sRGB-encoded colour -> value to write for the target format.
    fn convert(&self, c: [f32; 4]) -> [f32; 4] {
        convert_color(self.format, c)
    }

    /// Creates a renderer drawing into a window surface (blocks on adapter/device creation).
    pub fn new(window: Arc<winit::window::Window>) -> Result<Renderer, String> {
        Self::new_with(window, true)
    }

    pub fn new_with(window: Arc<winit::window::Window>, vsync: bool) -> Result<Renderer, String> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(window).map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .ok_or("no suitable GPU adapter")?;
        let (device, queue) = Self::request_device(&adapter)?;
        let (device, queue) = (Arc::new(device), Arc::new(queue));
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or("surface has no formats")?;
        let (w, h) = (size.width.max(1), size.height.max(1));
        let present_mode = if vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: w,
            height: h,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        let info = adapter.get_info();
        let mut r = Self::build(device, queue, format, (w, h));
        r.surface = Some((surface, config));
        r.adapter_info = format!("{} ({:?}, {:?})", info.name, info.device_type, info.backend);
        Ok(r)
    }

    /// Offscreen renderer (tests, snapshots). `software` forces a CPU/fallback adapter. Returns an
    /// error string when no adapter is available.
    pub fn new_headless(width: u32, height: u32, software: bool) -> Result<Renderer, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: software,
            compatible_surface: None,
        }))
        .ok_or("no suitable adapter")?;
        let info = adapter.get_info();
        let (device, queue) = Self::request_device(&adapter)?;
        let (device, queue) = (Arc::new(device), Arc::new(queue));
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut r = Self::build(device, queue, format, (width, height));
        r.offscreen = Some(r.make_offscreen());
        r.adapter_info = format!("{} ({:?}, {:?})", info.name, info.device_type, info.backend);
        Ok(r)
    }

    fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
        pollster::block_on(
            adapter.request_device(
                &wgpu::DeviceDescriptor {
                    label: Some("rtlv"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults()
                        .using_resolution(adapter.limits())
                        .using_alignment(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::Performance,
                },
                None,
            ),
        )
        .map_err(|e| e.to_string())
    }

    fn make_offscreen(&self) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen"),
            size: wgpu::Extent3d {
                width: self.size.0,
                height: self.size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// Embeddable constructor: shares the host application's device and queue (for example the
    /// ones owned by `egui_wgpu::RenderState`). No window or surface is created; draw with
    /// [`Renderer::render_to`] (own encoder + submit) or [`Renderer::prepare`] +
    /// [`Renderer::paint`] (inside a host render pass). `target_format` is the format of the
    /// views you will render into; sRGB formats are handled (colours are converted to linear).
    pub fn with_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        target_format: wgpu::TextureFormat,
    ) -> Renderer {
        let mut r = Self::build(device, queue, target_format, (1, 1));
        r.adapter_info = String::from("external device");
        r
    }

    fn build(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rtlv"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let entry = |binding: u32, ty: wgpu::BindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let storage = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rtlv-bgl"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(1, storage),
                entry(
                    2,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    3,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(4, storage),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rtlv-pl"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let mk = |label: &str,
                  vs: &str,
                  fs: &str,
                  layout: wgpu::VertexBufferLayout,
                  fmt: wgpu::TextureFormat,
                  blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[layout],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: fmt,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let rect_pipe = mk("rect", "vs_rect", "fs_rect", rect_layout(), format, blend);
        let edge_pipe = mk("edge", "vs_edge", "fs_edge", edge_layout(), format, blend);
        let glyph_pipe = mk(
            "glyph",
            "vs_glyph",
            "fs_glyph",
            glyph_layout(),
            format,
            blend,
        );
        let rect_pick = mk(
            "rect-pick",
            "vs_rect",
            "fs_rect_pick",
            rect_layout(),
            PICK_FORMAT,
            None,
        );
        let edge_pick = mk(
            "edge-pick",
            "vs_edge",
            "fs_edge_pick",
            edge_layout(),
            PICK_FORMAT,
            None,
        );

        let atlas_size = ATLAS_SIZE.min(device.limits().max_texture_dimension_2d);
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-atlas"),
            size: wgpu::Extent3d {
                width: atlas_size,
                height: atlas_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let (pick_tex, pick_view) = make_pick_target(&device, size.0, size.1);
        let main = View::new(&device);
        let ghost = View::new(&device);
        Renderer {
            device,
            queue,
            surface: None,
            offscreen: None,
            format,
            size,
            bgl,
            sampler,
            atlas,
            atlas_view,
            cache: GlyphCache::new(atlas_size),
            rect_pipe,
            edge_pipe,
            glyph_pipe,
            rect_pick,
            edge_pick,
            main,
            ghost,
            ghost_on: false,
            last: None,
            previous: None,
            pick_tex,
            pick_view,
            hover: Fade::default(),
            selected: Fade::default(),
            state_pending: false,
            highlight: HashSet::new(),
            marked: HashSet::new(),
            rubber_band: None,
            flow: false,
            started: Instant::now(),
            seen: None,
            trans: None,
            trans_hold: Vec2::ZERO,
            used_hold: 0,
            new_mark: None,
            mark_pin: None,
            transitions: true,
            trans_pin: None,
            options: FrameOptions::default(),
            stats: FrameStats::default(),
            adapter_info: String::new(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == self.size {
            return;
        }
        self.size = (w, h);
        if let Some((surface, config)) = &mut self.surface {
            config.width = w;
            config.height = h;
            surface.configure(&self.device, config);
        }
        if self.offscreen.is_some() {
            self.offscreen = Some(self.make_offscreen());
        }
        let (t, v) = make_pick_target(&self.device, w, h);
        self.pick_tex = t;
        self.pick_view = v;
    }

    /// Items to draw with the highlight glow (trace results); replaces the previous set. While the
    /// set is not empty all other wires are dimmed.
    pub fn set_highlight(&mut self, ids: &HashSet<Id>) {
        if *ids != self.highlight {
            self.highlight = ids.clone();
            self.state_pending = true;
        }
    }

    pub fn highlight(&self) -> &HashSet<Id> {
        &self.highlight
    }

    /// Multi-selection: every item of the set is drawn selected, in addition to the single
    /// [`Renderer::select`] item. Replaces the previous set; empty clears.
    pub fn set_selection_set(&mut self, ids: &HashSet<Id>) {
        if *ids != self.marked {
            self.marked = ids.clone();
            self.state_pending = true;
        }
    }

    pub fn selection_set(&self) -> &HashSet<Id> {
        &self.marked
    }

    /// Rubber-band rectangle `[x, y, w, h]` in physical pixels of the render target (negative
    /// sizes allowed); `None` removes it.
    pub fn set_rubber_band(&mut self, rect: Option<[f32; 4]>) {
        if rect != self.rubber_band {
            self.rubber_band = rect;
            self.state_pending = true;
        }
    }

    /// Animated dashes running along highlighted wires. Off by default: while on (and a highlight
    /// is set) the renderer reports [`Renderer::is_animating`] permanently.
    pub fn set_flow(&mut self, on: bool) {
        if self.flow != on {
            self.flow = on;
            self.state_pending = true;
        }
    }

    /// Enables/disables scene-swap and hover animations (default on).
    pub fn set_transitions_enabled(&mut self, on: bool) {
        self.transitions = on;
        if !on {
            self.trans = None;
            self.previous = None;
            self.ghost_on = false;
        }
    }

    /// Pins the transition progress in [0, 1] (tests/screenshots); `None` = wall clock.
    pub fn set_transition_progress(&mut self, p: Option<f32>) {
        self.trans_pin = p;
    }

    /// Marks `ids` of `scene` as new: a dashed outline and a "NEW" tag at any LOD, fading out
    /// over [`marker::MARK_SECS`] (from this call). Replaces earlier marks. The scene need not be
    /// rendered yet; items with a stable key stay marked across later re-layouts.
    pub fn set_new_marker(&mut self, scene: &Scene, ids: &HashSet<Id>) {
        self.new_mark = Marked::new(scene, ids.iter().map(|i| i.0)).map(|m| (m, Instant::now()));
        self.state_pending = true;
    }

    /// Removes the "new" marks at once.
    pub fn clear_new_marker(&mut self) {
        self.state_pending |= self.new_mark.take().is_some();
    }

    /// True until the frame after the marks have faded has been prepared.
    pub fn has_new_marker(&self) -> bool {
        self.new_mark.is_some()
    }

    /// Pins the marker age in seconds (tests/screenshots); `None` = wall clock.
    pub fn set_marker_time(&mut self, secs: Option<f32>) {
        self.mark_pin = secs;
    }

    /// True while another frame is needed: scene morph, hand-over, hover / selection fade, wire
    /// flow, "new" marker, or a state change not yet drawn. Combine with [`Camera::is_animating`].
    pub fn is_animating(&self) -> bool {
        self.trans.is_some()
            || self.ghost_on
            || self.state_pending
            || self.new_mark.is_some()
            || (self.flow && !self.highlight.is_empty())
    }

    pub fn set_hover(&mut self, id: Option<Id>) {
        self.state_pending |= self.hover.set(id);
    }

    pub fn hover(&self) -> Option<Id> {
        self.hover.now
    }

    pub fn select(&mut self, id: Option<Id>) {
        self.state_pending |= self.selected.set(id);
    }

    /// Currently selected item (set by `select`, typically from a click `pick`).
    pub fn selection(&self) -> Option<Id> {
        self.selected.now
    }

    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// Detects scene swaps: starts a hand-over (when the camera is flying between the scenes) or
    /// a morph.
    fn track_scene(&mut self, scene: &Scene, cam: &Camera) {
        let linked = cam.scene_link().is_some();
        if self
            .last
            .as_ref()
            .is_none_or(|s| s.generation != scene.generation)
        {
            let old = self.last.replace(Arc::new(scene.clone()));
            let snap = self.seen.take();
            self.trans = None;
            self.trans_hold = Vec2::ZERO;
            let hold = cam
                .hold()
                .filter(|h| h.generation == scene.generation && h.seq != self.used_hold);
            if let Some(h) = hold {
                self.used_hold = h.seq;
            }
            if self.transitions {
                if linked {
                    self.previous = old;
                } else if scene.live {
                    self.previous = None;
                } else {
                    self.previous = None;
                    self.trans = snap.map(|s| (s, Instant::now()));
                    self.trans_hold = hold.map_or(Vec2::ZERO, |h| h.delta);
                }
            }
            self.seen = Some(Snapshot::of(scene));
        }
        if !linked {
            self.previous = None;
        }
        self.ghost_on = self.previous.is_some();
    }

    fn make_globals(&self, cam: &Camera, theme: &Theme, alpha: f32, main: bool) -> Globals {
        let animate = self.transitions;
        let (hover_t, prev_t, _) = self.hover.values(animate);
        let (select_t, _, _) = self.selected.values(animate);
        let id = |i: Option<Id>| if main { i.map_or(0, |i| i.0) } else { 0 };
        let zl = cam.zoom / cam.pixels_per_point();
        let far = 1.0 - labels::show_alpha(crate::scene::Show::Detail, zl);
        let dim = main && !self.highlight.is_empty();
        let c = |v: Rgba| self.convert(v);
        let shadow = {
            let s = c(theme.shadow);
            [s[0], s[1], s[2], theme.shadow[3]]
        };
        Globals {
            viewport: [
                self.size.0 as f32,
                self.size.1 as f32,
                cam.zoom,
                self.started.elapsed().as_secs_f32() % 3600.0,
            ],
            cam: [
                cam.target.x,
                cam.target.y,
                cam.pixels_per_point(),
                if cam.is_animating() { 0.0 } else { 1.0 },
            ],
            layer: [cam.front_layer(), theme.light, alpha, dim as u32 as f32],
            ids: [
                id(self.hover.now),
                id(self.selected.now),
                id(self.hover.prev),
                (self.flow && main) as u32,
            ],
            anim: [hover_t, prev_t, select_t, far],
            bg: c(theme.bg),
            surface: c(theme.surface),
            surface_alt: c(theme.surface_alt),
            border: c(theme.border),
            frame: c(theme.frame),
            grid: c(theme.grid),
            shadow,
            text: c(theme.text),
            text_dim: c(theme.text_dim),
            wire: c(theme.wire),
            select: c(theme.select),
            hover: c(theme.hover),
            hilite: c(theme.highlight),
            fog: c(theme.fog),
            accent: theme.accent.map(c),
            bundle: theme.bundle_accents.map(c),
            tb: theme.tb_kind.map(c),
        }
    }

    /// Writes the uniforms, parameter table and highlight bits of a view and (re)creates its
    /// bind group when a buffer grew.
    fn bind_view(&mut self, ghost: bool, globals: Globals, fp: &FrameParams) {
        let view = if ghost {
            &mut self.ghost
        } else {
            &mut self.main
        };
        let mut rebind = view.bind.is_none();
        if fp.params.len() > view.params_cap {
            view.params_cap = fp.params.len().next_power_of_two();
            view.params = storage_buffer(&self.device, view.params_cap as u64 * 16);
            rebind = true;
        }
        // two bits per id: highlighted (trace), multi-selected
        let max_id = if ghost {
            0
        } else {
            self.highlight
                .iter()
                .chain(&self.marked)
                .map(|i| i.0)
                .max()
                .unwrap_or(0)
        };
        let words = (max_id as usize / 16 + 1).max(16).next_power_of_two();
        if words > view.hl_words {
            view.hl_words = words;
            view.hl = storage_buffer(&self.device, words as u64 * 4);
            rebind = true;
        }
        let mut bits = vec![0u32; view.hl_words];
        if !ghost {
            for (set, bit) in [(&self.highlight, 0), (&self.marked, 1)] {
                for id in set {
                    if id.0 != 0 {
                        bits[(id.0 >> 4) as usize] |= 1 << ((id.0 & 15) * 2 + bit);
                    }
                }
            }
        }
        self.queue
            .write_buffer(&view.hl, 0, bytemuck::cast_slice(&bits));
        self.queue
            .write_buffer(&view.globals, 0, bytemuck::bytes_of(&globals));
        self.queue
            .write_buffer(&view.params, 0, bytemuck::cast_slice(&fp.params));
        if rebind {
            view.bind = Some(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rtlv-bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: view.globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: view.params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: view.hl.as_entire_binding(),
                    },
                ],
            }));
        }
    }

    fn upload_geometry(
        &mut self,
        ghost: bool,
        generation: u64,
        rects: &[RectInst],
        edges: &[EdgeInst],
        ranges: &LayerRanges,
    ) {
        let view = if ghost {
            &mut self.ghost
        } else {
            &mut self.main
        };
        if generation != 0 && view.generation == generation {
            return;
        }
        view.generation = generation;
        view.ranges = ranges.clone();
        view.rects.write(&self.device, &self.queue, rects);
        view.edges.write(&self.device, &self.queue, edges);
    }

    fn upload_overlay(&mut self, ghost: bool, mut o: Overlay) {
        let view = if ghost {
            &mut self.ghost
        } else {
            &mut self.main
        };
        view.hud = 0..0;
        if !ghost && !self.options.hud.is_empty() {
            let mut quads = Vec::new();
            let size = [self.size.0 as f32, self.size.1 as f32];
            self.cache.layout(
                Face::Mono,
                &self.options.hud,
                13.0,
                [12.0, 22.0],
                size,
                &mut quads,
            );
            let start = o.glyphs.len() as u32;
            let color = [0.55, 0.58, 0.65, 1.0];
            o.glyphs.extend(quads.iter().map(|q| GlyphGpu {
                rect: q.rect,
                uv: q.uv,
                color,
                slant: [0.0; 4],
            }));
            view.hud = start..o.glyphs.len() as u32;
        }
        view.pills.write(&self.device, &self.queue, &o.pills);
        view.glyphs.write(&self.device, &self.queue, &o.glyphs);
        view.pill_ranges = o.pill_ranges;
        view.glyph_ranges = o.glyph_ranges;
    }

    fn upload_atlas(&mut self) {
        for u in self.cache.take_uploads() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: u.x,
                        y: u.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &u.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u.w),
                    rows_per_image: Some(u.h),
                },
                wgpu::Extent3d {
                    width: u.w,
                    height: u.h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Renders one frame to the window surface (or the offscreen target of a headless renderer).
    pub fn render(&mut self, scene: &Scene, camera: &Camera, theme: &Theme) -> Result<(), String> {
        let t0 = Instant::now();
        self.prepare(self.size, scene, camera, theme);
        let (frame, view) = match &self.surface {
            Some((surface, config)) => {
                let f = match surface.get_current_texture() {
                    Ok(f) => f,
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        surface.configure(&self.device, config);
                        return Ok(());
                    }
                    Err(e) => return Err(e.to_string()),
                };
                let v = f
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                (Some(f), v)
            }
            None => {
                let v = self
                    .offscreen
                    .as_ref()
                    .ok_or("no render target")?
                    .create_view(&wgpu::TextureViewDescriptor::default());
                (None, v)
            }
        };
        self.submit_frame(&view, theme);
        if let Some(f) = frame {
            f.present();
        }
        self.stats.cpu_ms = t0.elapsed().as_secs_f32() * 1000.0;
        Ok(())
    }

    /// Embeddable entry point: renders one frame into `view` (a `size_px` texture view whose
    /// format matches the `target_format` given to `with_device`; needs `RENDER_ATTACHMENT`).
    /// Clears to the theme background, records its own encoder and submits it on the shared
    /// queue. Resizes internal (pick) targets when `size_px` changes.
    pub fn render_to(
        &mut self,
        view: &wgpu::TextureView,
        size_px: (u32, u32),
        scene: &Scene,
        camera: &Camera,
        theme: &Theme,
    ) -> Result<(), String> {
        let t0 = Instant::now();
        self.prepare(size_px, scene, camera, theme);
        self.submit_frame(view, theme);
        self.stats.cpu_ms = t0.elapsed().as_secs_f32() * 1000.0;
        Ok(())
    }

    /// First half of a host-pass render (e.g. an egui paint callback): uploads the scene, lays out
    /// the text and computes the per-frame LOD table and uniforms. Must be followed by
    /// [`Renderer::paint`].
    pub fn prepare(&mut self, size_px: (u32, u32), scene: &Scene, camera: &Camera, theme: &Theme) {
        let t0 = Instant::now();
        self.resize(size_px.0, size_px.1);
        let mut cam = camera.clone();
        cam.resize(self.size.0 as f32, self.size.1 as f32);
        cam.rebase(scene.origin);
        self.track_scene(scene, &cam);

        // scene morph
        let mut blended = None;
        if let Some((from, start)) = &self.trans {
            let t = self
                .trans_pin
                .unwrap_or_else(|| start.elapsed().as_secs_f32() / morph::DURATION);
            if t >= 1.0 {
                self.trans = None;
            } else {
                let e = morph::ease(t);
                blended = Some(morph::blend(from, scene, e));
                // the camera is already at its final place: lag it with the morphing item
                cam.target -= self.trans_hold * (1.0 - e);
            }
        }

        // hand-over: the previous scene seen through a derived camera
        let link = cam.scene_link().filter(|_| self.ghost_on);
        let main_alpha = link.map_or(1.0, |l| morph::ease(l.t / 0.65));
        // old text leaves before the new text arrives: they never print over each other
        let main_text = link.map_or(1.0, |l| morph::incoming_text(l.t));
        let ghost = link.and_then(|l| {
            let old = self.previous.clone()?;
            let mut c = Camera::with_pixels_per_point(
                &old,
                [cam.viewport.x, cam.viewport.y],
                cam.pixels_per_point(),
            );
            c.rebase(old.origin);
            c.target = (cam.target - l.offset) / l.scale;
            c.zoom = cam.zoom * l.scale;
            Some((
                old,
                c,
                1.0 - morph::ease((l.t - 0.2) / 0.7),
                morph::outgoing_text(l.t),
            ))
        });
        self.ghost_on = ghost.is_some();

        let fp = frame::compute(scene, &cam, &self.options);
        let ghost = ghost.map(|(s, c, a, text)| {
            let fp = frame::compute(&s, &c, &self.options);
            let mut label_fp = fp.clone();
            fade_labels(&mut label_fp, text);
            (s, c, a, fp, label_fp)
        });

        let (runs, rects, ranges): (&[TextRun], &[RectInst], &LayerRanges) = match &blended {
            Some(b) => (&b.runs, &b.rects, &b.layers),
            None => (&scene.text_runs, &scene.rects, &scene.layers),
        };
        let n_layers = ranges.rects.len();
        let mut label_fp = fp.clone();
        fade_labels(&mut label_fp, main_text);
        let placed = labels::place_runs(runs, rects, &cam, &label_fp.params);
        let ghost_placed = ghost
            .as_ref()
            .map(|(s, c, _, _, label_fp)| labels::place(s, c, &label_fp.params));

        // "new" marker
        let mut marks = marker::Placed::default();
        if let Some((m, start)) = &self.new_mark {
            let t = self
                .mark_pin
                .unwrap_or_else(|| start.elapsed().as_secs_f32());
            if t >= marker::MARK_SECS {
                self.new_mark = None;
            } else {
                let edges = blended.as_ref().map_or(&scene.edges, |b| &b.edges);
                marks = marker::place(m, scene, rects, edges, &placed, &cam, t);
            }
        }
        let tag_alpha: Vec<f32> = marks
            .rects
            .iter()
            .filter(|r| r.style == style::SCREEN + style::NEW_TAG)
            .map(|r| morph::alpha_of(r.kind))
            .collect();

        // text layout; if the glyph atlas fills up, start it over once
        let format = self.format;
        let text_color = move |t: &TextRun, fog: f32| {
            convert_color(format, mix(token_color(theme, t.color), theme.fog, fog))
        };
        let mut cache = std::mem::take(&mut self.cache);
        let mut built = (None, None);
        let mut tag_quads: Vec<Quad> = Vec::new();
        for attempt in 0..2 {
            built.0 = overlay(&mut cache, runs, &placed, n_layers, &cam, text_color);
            built.1 = match (&ghost, &ghost_placed) {
                (Some((s, c, ..)), Some(l)) => overlay(
                    &mut cache,
                    &s.text_runs,
                    l,
                    s.layers.rects.len(),
                    c,
                    text_color,
                ),
                _ => Some(Overlay::default()),
            };
            tag_quads.clear();
            let size = [cam.viewport.x, cam.viewport.y];
            let tags_ok = marks.texts.iter().all(|&at| {
                cache.layout(
                    Face::Semibold,
                    marker::TAG_TEXT,
                    marks.px,
                    at,
                    size,
                    &mut tag_quads,
                )
            });
            if (built.0.is_some() && built.1.is_some() && tags_ok) || attempt == 1 {
                break;
            }
            cache.clear();
        }
        self.cache = cache;

        let globals = self.make_globals(&cam, theme, main_alpha, true);
        self.bind_view(false, globals, &fp);
        match &blended {
            Some(b) => self.upload_geometry(false, 0, &b.rects, &b.edges, &b.layers),
            None => self.upload_geometry(
                false,
                scene.generation,
                &scene.rects,
                &scene.edges,
                &scene.layers,
            ),
        }
        let mut main_overlay = built.0.unwrap_or_default();
        // tag text in the background colour, one fade for the whole marker
        let c = self.convert(theme.bg);
        let a = tag_alpha.first().copied().unwrap_or(0.0);
        let first = main_overlay.glyphs.len() as u32;
        main_overlay
            .glyphs
            .extend(tag_quads.iter().map(|q| GlyphGpu {
                rect: q.rect,
                uv: q.uv,
                color: [c[0], c[1], c[2], a],
                slant: [0.0; 4],
            }));
        self.main.mark_glyphs = first..main_overlay.glyphs.len() as u32;
        self.main
            .marks
            .write(&self.device, &self.queue, &marks.rects);
        self.main.marks_n = marks.rects.len() as u32;
        self.upload_overlay(false, main_overlay);
        self.main.layers = visible_layers(&fp, n_layers, blended.is_some());
        let dots = if self.options.hide_grid {
            Vec::new()
        } else {
            grid_dots(&cam)
        };
        self.main.backdrop.write(&self.device, &self.queue, &dots);
        self.main.backdrop_n = dots.len() as u32;
        let band: Vec<RectInst> = self
            .rubber_band
            .iter()
            .map(|&[x, y, w, h]| RectInst {
                rect: [x.min(x + w), y.min(y + h), w.abs(), h.abs()],
                radius: 2.0,
                style: style::SCREEN + style::RUBBER,
                ..Default::default()
            })
            .collect();
        self.main.band.write(&self.device, &self.queue, &band);
        self.main.band_n = band.len() as u32;

        if let Some((s, c, alpha, gfp, _)) = &ghost {
            let globals = self.make_globals(c, theme, *alpha, false);
            self.bind_view(true, globals, gfp);
            self.upload_geometry(true, s.generation, &s.rects, &s.edges, &s.layers);
            self.upload_overlay(true, built.1.unwrap_or_default());
            self.ghost.layers = visible_layers(gfp, s.layers.rects.len(), false);
        }
        self.upload_atlas();

        let (_, _, hover_busy) = self.hover.values(self.transitions);
        let (_, _, select_busy) = self.selected.values(self.transitions);
        self.state_pending = hover_busy || select_busy;

        let mut draws = (self.main.backdrop_n > 0) as u32
            + (!self.main.hud.is_empty()) as u32
            + self.main.band_n
            + (self.main.marks_n > 0) as u32
            + (!self.main.mark_glyphs.is_empty()) as u32;
        let views = [Some(&self.main), self.ghost_on.then_some(&self.ghost)];
        for v in views.into_iter().flatten() {
            for &l in &v.layers {
                let l = l as usize;
                draws += [
                    v.ranges.rects.get(l),
                    v.ranges.edges.get(l),
                    v.pill_ranges.get(l),
                    v.glyph_ranges.get(l),
                ]
                .iter()
                .filter(|r| r.is_some_and(|r| !r.is_empty()))
                .count() as u32;
            }
        }
        self.stats = FrameStats {
            visible_prims: fp.visible_primitives,
            draw_calls: draws,
            cpu_ms: t0.elapsed().as_secs_f32() * 1000.0,
        };
    }

    fn paint_view<'a>(&'a self, pass: &mut wgpu::RenderPass<'_>, v: &'a View) {
        let Some(bg) = v.bind.as_ref() else {
            return;
        };
        pass.set_bind_group(0, bg, &[]);
        let draw = |pass: &mut wgpu::RenderPass<'_>,
                    pipe: &wgpu::RenderPipeline,
                    buf: &wgpu::Buffer,
                    range: Option<&Range<u32>>| {
            if let Some(r) = range.filter(|r| !r.is_empty()) {
                pass.set_pipeline(pipe);
                pass.set_vertex_buffer(0, buf.slice(..));
                pass.draw(0..6, r.clone());
            }
        };
        for &l in &v.layers {
            let l = l as usize;
            draw(pass, &self.edge_pipe, &v.edges.buf, v.ranges.edges.get(l));
            draw(pass, &self.rect_pipe, &v.rects.buf, v.ranges.rects.get(l));
            draw(pass, &self.rect_pipe, &v.pills.buf, v.pill_ranges.get(l));
            draw(pass, &self.glyph_pipe, &v.glyphs.buf, v.glyph_ranges.get(l));
        }
    }

    /// Second half of a host-pass render: records the draw calls of the frame set up by the last
    /// [`Renderer::prepare`] into `pass` (no clear; the host owns the pass and its target).
    pub fn paint(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(bg) = self.main.bind.as_ref() else {
            return;
        };
        if self.main.backdrop_n > 0 {
            pass.set_bind_group(0, bg, &[]);
            pass.set_pipeline(&self.rect_pipe);
            pass.set_vertex_buffer(0, self.main.backdrop.buf.slice(..));
            pass.draw(0..6, 0..self.main.backdrop_n);
        }
        if self.ghost_on {
            self.paint_view(pass, &self.ghost);
        }
        self.paint_view(pass, &self.main);
        if self.main.marks_n > 0 {
            pass.set_bind_group(0, bg, &[]);
            pass.set_pipeline(&self.rect_pipe);
            pass.set_vertex_buffer(0, self.main.marks.buf.slice(..));
            pass.draw(0..6, 0..self.main.marks_n);
        }
        if !self.main.mark_glyphs.is_empty() {
            pass.set_bind_group(0, bg, &[]);
            pass.set_pipeline(&self.glyph_pipe);
            pass.set_vertex_buffer(0, self.main.glyphs.buf.slice(..));
            pass.draw(0..6, self.main.mark_glyphs.clone());
        }
        if self.main.band_n > 0 {
            pass.set_bind_group(0, bg, &[]);
            pass.set_pipeline(&self.rect_pipe);
            pass.set_vertex_buffer(0, self.main.band.buf.slice(..));
            pass.draw(0..6, 0..self.main.band_n);
        }
        if !self.main.hud.is_empty() {
            pass.set_bind_group(0, bg, &[]);
            pass.set_pipeline(&self.glyph_pipe);
            pass.set_vertex_buffer(0, self.main.glyphs.buf.slice(..));
            pass.draw(0..6, self.main.hud.clone());
        }
    }

    fn submit_frame(&mut self, view: &wgpu::TextureView, theme: &Theme) {
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        {
            let c = self.convert([theme.bg[0], theme.bg[1], theme.bg[2], 1.0]);
            let clear = wgpu::Color {
                r: c[0] as f64,
                g: c[1] as f64,
                b: c[2] as f64,
                a: 1.0,
            };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.paint(&mut pass);
        }
        self.queue.submit([enc.finish()]);
    }

    /// Blocking pick (tests, click handling where a stall is fine). Prefer [`Renderer::pick_async`].
    pub fn pick(&mut self, x: f32, y: f32) -> Option<Id> {
        self.pick_async(x, y).wait()
    }

    /// Non-blocking pick: renders the id pass for pixel `(x, y)` of the most recently prepared
    /// frame and starts an async readback. Poll the returned handle on later frames (never stalls).
    pub fn pick_async(&mut self, x: f32, y: f32) -> PickHandle {
        let ready = |id| PickHandle::ready(self.device.clone(), id);
        let Some(bg) = self.main.bind.as_ref() else {
            return ready(None);
        };
        if !(x >= 0.0 && y >= 0.0 && x < self.size.0 as f32 && y < self.size.1 as f32) {
            return ready(None);
        }
        let (xi, yi) = (x as u32, y as u32);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pick"),
            });
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pick"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.pick_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_scissor_rect(xi, yi, 1, 1);
            pass.set_bind_group(0, bg, &[]);
            let v = &self.main;
            let draw = |pass: &mut wgpu::RenderPass<'_>,
                        pipe: &wgpu::RenderPipeline,
                        buf: &wgpu::Buffer,
                        range: Option<&Range<u32>>| {
                if let Some(r) = range.filter(|r| !r.is_empty()) {
                    pass.set_pipeline(pipe);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..6, r.clone());
                }
            };
            for &l in &v.layers {
                let l = l as usize;
                // Wires first, then rects: ports and sockets win over the wire that starts at
                // their centre; label pills on wires win over both.
                draw(
                    &mut pass,
                    &self.edge_pick,
                    &v.edges.buf,
                    v.ranges.edges.get(l),
                );
                draw(
                    &mut pass,
                    &self.rect_pick,
                    &v.rects.buf,
                    v.ranges.rects.get(l),
                );
                draw(
                    &mut pass,
                    &self.rect_pick,
                    &v.pills.buf,
                    v.pill_ranges.get(l),
                );
            }
        }
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pick-readback"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.pick_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: xi, y: yi, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        PickHandle::start(self.device.clone(), buf)
    }

    /// Reads back the offscreen target as tightly packed RGBA8 (headless renderers only).
    pub fn read_rgba(&self) -> Result<Vec<u8>, String> {
        let tex = self.offscreen.as_ref().ok_or("not an offscreen renderer")?;
        let (w, h) = self.size;
        let bpr = (w * 4).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (bpr * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("readback"),
            });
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
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h as usize {
            let s = row * bpr as usize;
            out.extend_from_slice(&data[s..s + (w * 4) as usize]);
        }
        drop(data);
        buf.unmap();
        Ok(out)
    }
}
