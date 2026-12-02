//! Startup platform fix-ups (WSLg socket, Mesa d3d12 driver) and wgpu adapter selection.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use eframe::wgpu;

const WSLG_RUNTIME: &str = "/mnt/wslg/runtime-dir";
const WSL_GPU_DEVICE: &str = "/dev/dxg";
const MESA_D3D12: &str = "/usr/lib/x86_64-linux-gnu/dri/d3d12_dri.so";

/// Environment changes wanted on this machine. Pure: the environment and file system are
/// injected.
///
/// * `WAYLAND_DISPLAY` names a socket that `$XDG_RUNTIME_DIR` does not contain but WSLg does:
///   point it at the WSLg socket (absolute paths are valid Wayland display names).
/// * WSL with a paravirtual GPU and Mesa's d3d12 driver installed: ask Mesa for it, otherwise
///   GL ends up on a software rasteriser.
pub fn plan_env(
    var: impl Fn(&str) -> Option<OsString>,
    exists: impl Fn(&Path) -> bool,
) -> Vec<(&'static str, OsString)> {
    let mut out = Vec::new();
    if let Some(display) = var("WAYLAND_DISPLAY").filter(|d| !d.is_empty()) {
        let d = PathBuf::from(&display);
        let reachable = d.is_absolute()
            || var("XDG_RUNTIME_DIR").is_some_and(|r| exists(&Path::new(&r).join(&d)));
        let wslg = Path::new(WSLG_RUNTIME).join(&d);
        if !reachable && exists(&wslg) {
            out.push(("WAYLAND_DISPLAY", wslg.into_os_string()));
        }
    }
    let wsl_gpu = exists(Path::new(WSL_GPU_DEVICE)) && exists(Path::new(MESA_D3D12));
    let user_choice = [
        "GALLIUM_DRIVER",
        "LIBGL_ALWAYS_SOFTWARE",
        "WGPU_ADAPTER_NAME",
    ]
    .iter()
    .any(|k| var(k).is_some());
    if wsl_gpu && !user_choice {
        out.push(("GALLIUM_DRIVER", "d3d12".into()));
    }
    out
}

/// Draw our own window frame? On Wayland under WSLg there are no server-side decorations, and
/// the toolkit's substitute is a set of extra surfaces sized for the window around it; a window
/// without them has nothing that could keep showing the old size after maximize / fullscreen.
/// `RTLV_DECORATIONS=system` keeps the toolkit frame, `=own` forces ours.
pub fn own_window_frame(
    var: impl Fn(&str) -> Option<OsString>,
    exists: impl Fn(&Path) -> bool,
) -> bool {
    match var("RTLV_DECORATIONS").as_deref().and_then(|v| v.to_str()) {
        Some("own") => true,
        Some("system") => false,
        _ => {
            var("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) && exists(Path::new(WSLG_RUNTIME))
        }
    }
}

/// Apply [`plan_env`] to the process environment.
///
/// # Safety
/// Must be called while the process is still single threaded (first thing in `main`).
#[allow(unsafe_code)]
pub unsafe fn apply_env() {
    for (k, v) in plan_env(|k| std::env::var_os(k), |p| p.exists()) {
        eprintln!("rtlv: setting {k}={}", v.to_string_lossy());
        // SAFETY: the caller guarantees no other thread exists yet.
        unsafe { std::env::set_var(k, v) };
    }
}

/// Preference of an adapter (higher wins); software rasterisers rank last.
pub fn adapter_score(name: &str, kind: wgpu::DeviceType, backend: wgpu::Backend) -> u32 {
    let n = name.to_ascii_lowercase();
    let software = kind == wgpu::DeviceType::Cpu
        || [
            "llvmpipe",
            "softpipe",
            "lavapipe",
            "swiftshader",
            "basic render",
        ]
        .iter()
        .any(|s| n.contains(s));
    let class = if software {
        0
    } else {
        match kind {
            wgpu::DeviceType::DiscreteGpu => 4,
            wgpu::DeviceType::IntegratedGpu => 3,
            _ => 2,
        }
    };
    // among equals the native APIs beat GL
    class * 2 + u32::from(backend != wgpu::Backend::Gl)
}

fn describe(a: &wgpu::Adapter) -> String {
    let i = a.get_info();
    format!("{} ({:?}, {:?})", i.name, i.device_type, i.backend)
}

fn select_adapter(
    adapters: &[wgpu::Adapter],
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, String> {
    let wanted = std::env::var("WGPU_ADAPTER_NAME")
        .ok()
        .map(|s| s.to_ascii_lowercase());
    let usable = adapters.iter().filter(|a| {
        surface.is_none_or(|s| a.is_surface_supported(s))
            // the canvas reads storage buffers in the vertex stage
            && a.get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::VERTEX_STORAGE)
            && wanted
                .as_ref()
                .is_none_or(|w| a.get_info().name.to_ascii_lowercase().contains(w))
    });
    let best = usable.max_by_key(|a| {
        let i = a.get_info();
        adapter_score(&i.name, i.device_type, i.backend)
    });
    for a in adapters {
        eprintln!("rtlv: adapter available: {}", describe(a));
    }
    best.cloned()
        .ok_or_else(|| "no wgpu adapter can present to this window".to_owned())
}

/// eframe wgpu configuration: our adapter choice and limits that also work on GL.
pub fn wgpu_configuration() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew {
        native_adapter_selector: Some(Arc::new(select_adapter)),
        ..Default::default()
    };
    setup.device_descriptor = Arc::new(|adapter| wgpu::DeviceDescriptor {
        label: Some("rtlv device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_defaults()
            .using_resolution(adapter.limits())
            .using_alignment(adapter.limits()),
        memory_hints: wgpu::MemoryHints::default(),
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn plan(env: &[(&str, &str)], files: &[&str]) -> Vec<(&'static str, String)> {
        let env: HashMap<&str, &str> = env.iter().copied().collect();
        plan_env(
            |k| env.get(k).map(OsString::from),
            |p| files.iter().any(|f| Path::new(f) == p),
        )
        .into_iter()
        .map(|(k, v)| (k, v.to_string_lossy().into_owned()))
        .collect()
    }

    const SOCK: &str = "/mnt/wslg/runtime-dir/wayland-0";

    #[test]
    fn finds_wslg_socket_only_when_needed() {
        let env = [
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_RUNTIME_DIR", "/run/user/1000/"),
        ];
        assert_eq!(
            plan(&env, &[SOCK]),
            vec![("WAYLAND_DISPLAY", SOCK.to_owned())]
        );
        // reachable through XDG_RUNTIME_DIR: untouched
        assert!(plan(&env, &[SOCK, "/run/user/1000/wayland-0"]).is_empty());
        // absolute, empty or unset names and non-WSL machines: untouched
        assert!(plan(&[("WAYLAND_DISPLAY", "/x/wayland-0")], &[SOCK]).is_empty());
        assert!(plan(&[("WAYLAND_DISPLAY", "")], &[SOCK]).is_empty());
        assert!(plan(&[], &[SOCK]).is_empty());
        assert!(plan(&env, &[]).is_empty());
    }

    #[test]
    fn asks_for_d3d12_unless_the_user_chose() {
        let files = [WSL_GPU_DEVICE, MESA_D3D12];
        assert_eq!(
            plan(&[], &files),
            vec![("GALLIUM_DRIVER", "d3d12".to_owned())]
        );
        assert!(plan(&[("GALLIUM_DRIVER", "llvmpipe")], &files).is_empty());
        assert!(plan(&[("LIBGL_ALWAYS_SOFTWARE", "1")], &files).is_empty());
        assert!(plan(&[], &[MESA_D3D12]).is_empty());
    }

    #[test]
    fn own_frame_only_on_wslg_wayland() {
        let own = |env: &[(&str, &str)], wslg: bool| {
            let env: HashMap<&str, &str> = env.iter().copied().collect();
            own_window_frame(
                |k| env.get(k).map(OsString::from),
                |p| wslg && p == Path::new(WSLG_RUNTIME),
            )
        };
        let way = ("WAYLAND_DISPLAY", "wayland-0");
        assert!(own(&[way], true));
        assert!(!own(&[way], false));
        assert!(!own(&[], true));
        assert!(!own(&[way, ("RTLV_DECORATIONS", "system")], true));
        assert!(own(&[("RTLV_DECORATIONS", "own")], false));
    }

    #[test]
    fn hardware_beats_software() {
        use wgpu::{Backend, DeviceType};
        let lvp = adapter_score("llvmpipe (LLVM 20)", DeviceType::Cpu, Backend::Vulkan);
        let soft_gl = adapter_score("llvmpipe", DeviceType::Other, Backend::Gl);
        let d3d = adapter_score("D3D12 (NVIDIA)", DeviceType::Other, Backend::Gl);
        let vk = adapter_score("NVIDIA", DeviceType::DiscreteGpu, Backend::Vulkan);
        assert!(vk > d3d && d3d > lvp && lvp > soft_gl);
        let warp = adapter_score(
            "D3D12 (Microsoft Basic Render Driver)",
            DeviceType::Other,
            Backend::Gl,
        );
        assert!(warp < d3d);
    }
}
