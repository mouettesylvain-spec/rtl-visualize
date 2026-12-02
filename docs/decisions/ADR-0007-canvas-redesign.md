# ADR-0007 Canvas redesign: flat infinite canvas, one wire per bundle, persistent trace
Accepted (user feedback after first windowed run, 2026-12-02). Amends contracts 05, 06; supersedes the tilt default of ADR-0004.
- Canvas is a flat (0 deg tilt) infinite canvas: crisp text and clean geometry beat the 2.5D tilt. Depth = scale, shadow, fade, parallax.
- Motion: inertial pan, smooth cursor-anchored zoom, animated dive/up, fit and expand/collapse.
- Text must be anti-aliased and sharp at any zoom and DPI, and never overlap: fit, ellipsize or hide.
- A collapsed bundle connection is exactly ONE wire (thick, labelled protocol + signal count) at every LOD. Member wires appear only when expanded.
- Signal trace persists across navigation until explicitly closed; the panel explains itself.
- (after T9a) SDF text replaced by size-exact glyph rasterisation; cards accented per module, not per depth; global nets shown as legend + card dots; LOD Mid/Near = 70/120 logical px; colliding wire labels hide at far zoom.
- Pins connected only through glue logic show a dashed stub tagged `ƒ net` / `const` / `expr` (never look unconnected). Known limit: DB stores no expressions, so one-operand assigns may be drawn as plain wires; a "pure wire" flag on flow edges is a future db change.
- (after T9b) Trace highlight is wired-only by default; app-drawn window frame on WSLg to avoid stale decoration surfaces.
