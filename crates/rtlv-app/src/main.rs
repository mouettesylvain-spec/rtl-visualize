use rtlv_app::app::App;
use rtlv_app::canvas::{CanvasBackend, ListCanvas, RenderCanvas};
use rtlv_app::drive::{Driven, parse_script};
use rtlv_app::platform;
use rtlv_app::state::{Session, default_session_path};

fn main() -> eframe::Result {
    // SAFETY: first statement of `main`, no other thread exists yet.
    unsafe { platform::apply_env() };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = rtlv_app::cli::parse(&args).and_then(|o| {
        let script = match (&o.script, &o.screenshot) {
            (None, None) => None,
            (s, shot) => {
                let mut steps = parse_script(s.as_deref().unwrap_or(""))?;
                if let Some(p) = shot {
                    steps.push(rtlv_app::drive::Step::Shot(p.clone()));
                }
                Some(steps)
            }
        };
        Ok((o, script))
    });
    let (opts, script) = match parsed {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // before any thread that could make a temporary file
    let scratch = rtlv_app::scratch::start();
    let session_path = opts.session.clone().or_else(default_session_path);
    let (mut session, warn) = match &session_path {
        Some(p) => Session::load(p),
        None => (Session::default(), None),
    };
    if let Some(w) = warn {
        eprintln!("rtlv: {w}");
    }
    let size = opts.size.unwrap_or([1400, 850]);
    let native = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([size[0] as f32, size[1] as f32])
            .with_min_inner_size([760.0, 480.0])
            .with_title("rtlv"),
        wgpu_options: platform::wgpu_configuration(),
        ..Default::default()
    };
    let scale = opts.ui_scale;
    let own_frame = platform::own_window_frame(|k| std::env::var_os(k), |p| p.exists());
    let native = eframe::NativeOptions {
        viewport: native.viewport.clone().with_decorations(!own_frame),
        ..native
    };
    let ran = eframe::run_native(
        "rtlv",
        native,
        Box::new(move |cc| {
            if let Some(s) = &cc.wgpu_render_state {
                let i = s.adapter.get_info();
                eprintln!(
                    "rtlv: wgpu adapter: {} ({:?}, {:?} backend, driver {})",
                    i.name, i.device_type, i.backend, i.driver_info
                );
            }
            if let Some(z) = scale {
                cc.egui_ctx.set_zoom_factor(z);
            }
            let canvas: Box<dyn CanvasBackend> = match RenderCanvas::new(cc) {
                Some(c) => Box::new(c),
                None => Box::new(ListCanvas::default()),
            };
            let source = opts.source.clone().or_else(|| {
                session
                    .design
                    .clone()
                    .map(rtlv_app::pipeline::Source::Design)
            });
            if let Some(rtlv_app::pipeline::Source::Design(p)) = &source {
                session.design = Some(p.clone());
            }
            let mut app = App::new(canvas, session, session_path);
            app.set_project_override(opts.project.clone());
            app.enable_convention_files();
            app.set_editor_config(rtlv_app::launch::default_config_path());
            app.custom_frame = own_frame;
            app.set_watch(!opts.no_watch);
            app.set_notify_dir(rtlv_cli::ipc::default_dir());
            app.set_uvm(opts.uvm.clone());
            app.set_uvm_test(opts.uvm_test.clone());
            if let Some(src) = source {
                app.start(&cc.egui_ctx, src);
            }
            if opts.uvm_topology.is_some() {
                app.set_uvm_topology(opts.uvm_topology.clone());
            }
            Ok(match script {
                Some(steps) => Box::new(Driven::new(app, steps)) as Box<dyn eframe::App>,
                None => Box::new(app),
            })
        }),
    );
    drop(scratch);
    ran
}
