# T9a Canvas redesign: render, scene, layout
**Owner agent:** render-engineer · **Owns (files):** crates/rtlv-render, crates/rtlv-scene, crates/rtlv-layout (this brief overrides the one-crate rule) · **Depends on:** T5, T8 · **Contracts to read:** 05 (all), 04 §Rules, ADR-0007
## Goal
The user ran the app and found blocks rough, low resolution, text overlapping when zoomed on a block, and protocol bundles drawn as many wires.
They asked to be "really ambitious": a clean modern infinite canvas (think Figma / tldraw / Linear / React Flow) with animations.
## Acceptance criteria (testable)
- Visual redesign, both themes: refined palette, flat camera, rounded cards with soft shadows and header (instance name, module name, param chips), tidy port rows, subtle dot grid that scales with zoom, smooth curved or rounded-corner wires, clear hover/select states, generous spacing.
- Text sharp and anti-aliased at any zoom and at pixels-per-point 1, 1.5, 2. A proportional UI font is welcome (permissive licence, bundled). Replace the current SDF approach if it cannot meet this.
- No label overlaps another label or leaves its box: layout sizes boxes from real text metrics; fit/ellipsize/hide per LOD. Test on mini_riscv and axi_ahb at several zooms.
- A collapsed bundle connection is exactly one thick wire (no member lanes, one per protocol connection even with both directions), labelled e.g. "APB · 7"; expanding shows members. Test on apb_prefixed and axi_ahb.
- Motion API usable by the app: inertial pan, cursor-anchored smooth zoom, animated fit/dive/up, hover transitions; `is_animating()` goes false when settled. Optional wire flow animation on highlight only.
- Performance: instanced/batched drawing; idle scene requests no repaints. The target machine may use a software GL driver, so keep fill cost modest (no heavy full-screen blur).
- Keep rtlv-app compiling; if a public API change requires it, make only the minimal edits there and list them.
- Save PNG snapshots of mini_riscv root and one dived module (dark + light, 1600x1000) to docs/handoffs/img/t9a-*.png, and LOOK at them with Read; iterate until they are clean.
- fmt, clippy -D warnings, cargo test --workspace green. Update goldens only after checking they are right.
## Out of scope
egui panels, convention editor, trace panel, window handling (T9b).
## Handoff
Write `docs/handoffs/T9a.md` (≤20 lines), including what the app must call for motion.
