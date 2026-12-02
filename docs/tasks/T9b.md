# T9b App: resize bug, motion, chrome restyle, convention editor, signal trace
**Owner agent:** ui-engineer · **Owns (files):** crates/rtlv-app (plus crates/rtlv-render only if the resize bug is rooted there) · **Depends on:** T9a · **Contracts to read:** 05, 06, ADR-0007, docs/handoffs/T9a.md
## Goal
Fix what the user saw in the first windowed run and make the whole app look like one modern, animated product.
## Acceptance criteria (testable)
- Bug: "when going full screen the initial window stays on the HUD" (stale initial-size picture/overlay remains after maximize/fullscreen). Find the root cause, fix, add a resize regression test. If not reproducible headless, say so plainly.
- Wire T9a motion: drag pan with inertia, wheel/trackpad zoom at cursor, animated fit/dive/up, keyboard shortcuts (fit, zoom, fullscreen F11); repaint only while animating.
- Chrome restyle from theme tokens: fonts, spacing, panels, breadcrumb, tree, info panel, Ctrl+K palette; floating canvas controls (zoom, fit). Correct at pixels-per-point 1 and 2.
- Convention editor: clearly separated sections (rule list, rule form, live preview, import/export) with headings, cards, aligned fields, scrolling, resizable; usable at 1400x850.
- Signal trace panel: title names the traced signal, one line explaining it, drivers and loads grouped; clicking a row navigates/highlights and the panel STAYS open (survives scene change); closes only via close button, Esc or new trace; selected row marked. Tests for this.
- Add `--screenshot PATH` (render a few frames, save the window as PNG, exit) so the windowed app can be checked. On this WSL machine run it with WAYLAND_DISPLAY=/mnt/wslg/runtime-dir/wayland-0. Log the wgpu adapter name/backend at startup.
- Make the app find the WSLg socket itself when XDG_RUNTIME_DIR lacks it, if this can be done safely before threads start.
- Take screenshots (main view, dived module, convention editor, trace panel, both themes) into docs/handoffs/img/t9b-*.png, LOOK at them with Read and iterate.
- fmt, clippy -D warnings, cargo test --workspace green.
- From T9a: call `cam.update(dt)` each frame; `zoom_smooth` for wheel; `drag_*` instead of `pan_px`; on scene swap keep the camera and call `cam.transition(old, new)`; fix the hovered canvas picking+repainting every frame (never idle).
## Out of scope
Backward trace and merged-edge endpoint lists (T6b-proposal); file-open dialog.
## Handoff
Write `docs/handoffs/T9b.md` (≤20 lines): root cause of the resize bug, how verified, what is not verified.
