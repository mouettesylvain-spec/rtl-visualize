# T9a handoff (canvas redesign) - scripts/check.sh green (335 tests incl. T9b, slang present)
**Done:** flat 2D camera (tilt removed); cards/tags/rail legend/dot grid; rounded wires; one thick labelled wire per bundle connection (no member lanes); Lato (OFL) + DejaVu Mono rasterised at exact pixel size (SDF gone); boxes sized from font metrics.
**App must call (wired by T9b, see T9b.md):**
- each frame `cam.update(dt)`; repaint if `cam.is_animating() || renderer.is_animating()`.
- wheel/pinch `cam.zoom_smooth(px, factor)`; drag `drag_start()`, `drag(delta_px, dt)`, `drag_end()` (instead of `pan_px`); `fit`/`fit_rect`.
- on new scene (dive, up, expand): keep the camera and call `cam.transition(&old.render_scene, &new.render_scene)` instead of `camera = None`.
- optional `renderer.set_flow(true)` (dashes on highlight; repaints continuously while a highlight exists).
**App edits made (canvas.rs only):** `Camera::with_pixels_per_point` + `set_pixels_per_point(ppp)`; repaint while `renderer.is_animating()`.
**API changes:** `TextRun`/`RectInst`(style,param)/`EdgeInst`(shape,dist,ctr) new fields; `Scene.glyphs`, `MEMBER_EDGE` gone; `project`/`unproject` lose z; `Item.key`; new `labels`, `Theme` tokens. Layout: `NodeSpec.{port_y,label_gap,label_gap_in}`.
**Behaviour:** global-net-only ports are rail dots + legend, not rows; shared trunk per source port; goldens regenerated after review. A lone member of a collapsed bundle wired to a plain pin gets its own named pin and a neutral wire (`halted` <- `m_pslverr`); every pin is labelled.
**Logic cues:** unwired pins connected via assign/process/expression get a dashed stub `ƒ net` (`const` for tie-offs; click = net, traceable); a hollow pin without stub = no use found. `assign y = s.field;` is drawn as a wire.
**DB limits (for db/frontend owner):** no expressions stored, so a one-operand `assign` (`pc4 = pc + 4`, `~a`) is aliased as a wire (pre-existing for whole nets, now also struct fields); ComplexExpr flags carry no source text or nets (stub reads `expr`).
**Post-T9b fixes:** card names no longer vanish at 0.55-0.58 zoom: one title slides centre<->header (`TextRun.{keep,far}`, `labels::TITLE_MOVE`), never below legible size, ellipsized, hidden only when no line fits; boundary tags use the same rule; chips/stubs fade with their own text, so no blank pills. `Label.text` = shortened name. Sweep test 0.08-1.6.
**App owner:** `view::legible_zoom` is no longer needed (names show at every zoom); it still passes (`OVERVIEW_FADE[0]`=0.50, `DETAIL_FADE[1]`=0.64 unchanged) and can be removed.
**Fixed old bugs:** module boundary ports were never wired (driver/load inverted); modules without instances drew no ports.
**Contract 05 needs update (orchestrator/ADR):** "SDF text" -> coverage atlas; card colour is per module, not per depth; Far LOD = faint wires; MID/NEAR = 70/120 logical px.
**Open:** at far zoom a wire label that would collide is hidden; overlap tests cover settled frames (text vs text/box, not text vs wire, not mid-animation); `Navigator` unused by the app.
**Not verified:** windowed app after these fixes, feel of motion, flow visuals. Perf llvmpipe release 1600x1000 mini_riscv root ~8 ms/frame; 357k-prim stress ~227 ms. Snapshots `img/t9a-*.png`.
