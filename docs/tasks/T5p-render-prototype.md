# T5p First render prototype (INSTRUCTIONS — not started)
**Owner:** render-engineer · **Owns:** `crates/rtlv-render/**` (+ `examples/proto.rs`), `docs/handoffs/T5p.md` · **Depends:** none (synthetic data; no DB/layout) · **Contracts:** 05
## Goal
De-risk the visual concept before real data exists: layered 2.5D semantic-zoom view, themes, picking, 60 fps. Throwaway scene data, production-quality renderer structure.
## Scope
1. `winit` + `wgpu` window; run with `cargo run -p rtlv-render --example proto [-- --stress]`. Pin dependency versions.
2. Synthetic scene (`rtlv-render::demo`): 4-level hierarchy (root → ~8 → ~8 → ~20 leaves). Each module = rounded rect + name, ports on left/right edges, ~30% of ports grouped into bundles (thicker + count badge), orthogonal edges between siblings. Simple grid/row positions.
3. Layers: depth = z. Camera: position, zoom, tilt (15–35°). Zooming toward a box past a threshold "dives": it becomes the front layer, the previous layer fades (translucent + depth fog). Zoom out/Backspace reverses. Animated ≥200 ms ease, no popping.
4. Semantic LOD: far = name + colored box; mid = bundles + bundled edges; near = individual ports, labels (SDF/glyph-atlas text), param chips.
5. Instanced drawing: SDF rounded rects, polylines with soft glow (dark) / soft shadow (light); one draw call per primitive class.
6. Picking via id-buffer pass; hover highlight, click select; `Renderer::selection()`.
7. Themes: `Theme` tokens (doc 05) `dark()`/`light()`; key `T` toggles with ≤150 ms cross-fade.
8. Input: wheel zoom-to-cursor, drag pan, Backspace = up, `1/2/3` force LOD, `F` fit; HUD with frame time and visible primitive count.
## API to freeze (record in handoff)
`Scene` (instance arrays: rects, ports, edges, text runs, ids, depth), `Renderer::new(&Window)`, `render(&Scene,&Camera,&Theme)`, `pick(x,y)->Option<Id>`, `Camera::{dive_to(id), up(), update(dt)}`. The layout crate later produces `Scene`.
## Acceptance
≥60 fps on ≥100k visible primitives (`--stress`); continuous dive/up; correct picking at all LODs; both themes legible and WCAG-AA contrast tests pass.
## Tests (required)
Unit: camera math (zoom-to-cursor invariant, dive thresholds, ease endpoints), LOD thresholds, theme contrast, instance-buffer packing. Headless software-adapter (skip with message if none): snapshot per theme × LOD, picking grid test, frame-time smoke bench.
## Out of scope
Real DB/layout/heuristics, egui panels, edge-routing quality.
## Handoff
`docs/handoffs/T5p.md` ≤20 lines + screenshots under `docs/handoffs/img/`.
