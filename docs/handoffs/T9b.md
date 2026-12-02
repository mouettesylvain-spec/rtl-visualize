# T9b handoff: rtlv-app - scripts/check.sh green (335 tests, slang present)
**Resize bug, cause A (certain, from code):** the canvas never refitted on resize, so the diagram stayed at its initial-window size. Fixed (refit until the user moves the view); regression `tests/canvas.rs::resize_makes_canvas_and_picture_follow_the_window`.
**Cause B (plausible, NOT seen):** on WSLg winit draws title bar/shadow as 5 subsurfaces sized for the window; on WSLg Wayland we now draw our own frame (top bar + edge resize), WAYLAND_DEBUG shows them destroyed at startup. `RTLV_DECORATIONS=system` reverts. Screenshots are the app surface, not the compositor: USER MUST CONFIRM.
**Platform:** finds the WSLg socket; sets `GALLIUM_DRIVER=d3d12`; adapter = RTX 2060 via GL (otherwise llvmpipe), logged. X11 unusable here (libxkbcommon-x11 missing).
**Done:** inertia, cursor zoom, zoom-to-dive/up, animated fit/flights, keys (F + - 0 arrows Enter Backspace Esc F11 Ctrl+K), floating controls, restyled chrome (Lato, fonts copied to `assets/`), editor cards, search palette.
**Trace:** named, persists across navigation, closes by x/Esc/new trace. Canvas lights only the wired nets; checkbox adds downstream (db trace follows flow edges; `a=b` counts as logic). Clicking a thick bundle wire now lists its rows. Selected row is outlined and its pin gets the canvas selection.
**Follow-up:** `view::legible_zoom` removed (render fixed the LOD gap).
**API:** `CanvasBackend::{set_theme (was set_dark), command, view_info}`, `view::View`, `RenderCanvas::headless`, `TraceResult::{lit,wired,nets}`, `--screenshot/--script/--size/--ui-scale` (`drive.rs`).
**Launch (verified from repo root, empty cache, 11 modules built):** `cargo run -p rtlv-app -- --sv tests/fixtures/mini_riscv/*.sv --top rv_top` (slang order-independent; adding `--screenshot P` was used to check).
**Verified:** windowed screenshots `img/t9b-*.png` (ppp 1 and 2, fullscreen, both themes); idle canvas 3 frames per 2 s incl. wake-up; injected mouse click on a wire picks and traces.
**Not verified:** real mouse/trackpad/pinch, own-frame move/resize/minimize by hand, feel of motion, Wayland ghost gone, non-WSL desktops. Renderer flow dashes left off.
**Limit:** a bundled wire whose end pills are ambiguous (same module and bundle key twice, no shared signal) falls back to the scene's full-cone highlight and lists no rows.
**Contract 06 (orchestrator):** may record own window frame on WSLg, wired-only trace highlight with downstream toggle, background click no longer closing the trace.
**Scope note:** read public signatures plus some camera/renderer/trace code in rtlv-render, rtlv-scene, rtlv-db; edited only crates/rtlv-app and docs/handoffs.
