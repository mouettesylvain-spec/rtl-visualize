# 06 UI spec (CONTRACT)  _(owner: ui-engineer · status: DRAFT v0)_
- Left: hierarchy tree (lazy, search/filter, click → fly camera to module).
- Center: layered canvas (05). Click box → select; double-click/scroll-in → dive; Backspace/scroll-out → up. Breadcrumb bar on top.
- Right: info panel for selection: module/def name, instance path, **source file:line (click to copy/open)**, resolved **parameters** table (overrides highlighted),
  ports (grouped), child count, DB key/hash, build time.
- Search (Ctrl+K): instances, modules, ports, nets; jump.
- Toggles: raw vs bundled, show globals, theme.
- State: selection/camera in URL-like session file for restore.

## Additions (v1)
- Theme: View menu -> System/Light/Dark, persisted.
- Collapse controls: per-port chevron, global "expand all structs/bundles", remembered per module definition.
- **Convention editor** panel: list rules (layered source shown), live preview of matched signals on the selected module, add/edit/delete, import/export TOML, validation errors inline.
- **Signal trace**: click a net/bundle -> highlight its path across hierarchy layers (drivers/loads), with list view.
## Revisions (ADR-0007)
- Convention editor: clearly separated sections (rule list, rule form, preview, import/export) with headings, spacing, cards; usable at default window size.
- Signal trace panel: titled with the traced signal, one-line explanation, drivers and loads grouped; clicking a row navigates and highlights while the panel stays open; closes only by its close button, Esc, or a new trace.
- Window resize/maximize/fullscreen: canvas and overlays follow the new size with no stale content.
- Chrome (panels, menus, fonts, spacing) shares the canvas theme tokens.
## Required tests
egui interaction tests: select, dive/up, search jump, theme switch persists, expand/collapse, convention edit -> view updates, trace highlight.
Also: trace panel survives row click/navigation; window resize updates canvas size.
Trace highlight lights only the signal's own wires by default; downstream-through-logic is an opt-in checkbox. On WSLg Wayland the app draws its own window frame (`RTLV_DECORATIONS=system` reverts) (ADR-0007).
## Arrangement and grouping (ADR-0008)
Drag a block to move it (drag on empty canvas pans); undo and reset layout; saved to the project file. Ctrl/Shift-click and Shift-drag box select signals -> "Create bundle" with proposed regex, preview, save to user/workspace.
Suggestions panel on entering a module: preview, accept (user/workspace), dismiss (remembered). Long parameter values are truncated with expand/copy and never widen panels.
Tests: drag persists and restores; selection -> saved rule -> view updates; suggestion accept/dismiss.
Suggestion dismissals live in the session file. Modules too large to read at full fit open at a readable zoom with a pan hint; `F` shows all (ADR-0008).

## Live editing and fixes (ADR-0009, ADR-0012)
Update on save with non-blocking status/error banner; last good view kept per ADR-0009; follow edits (toggle); open-at-line in the user's editor.
Dive-on-zoom needs readable text; tall blocks need extra scroll (hint); leaf modules never auto-dive.
Panels never blank to "loading" while refreshing content they already show. Conventions window per ADR-0012.
Signal panel (ADR-0011): tabs Code (default) and Drivers and loads. Right panel has an Issues tab (module or design); View toggles unconnected markers.

## Testbench view (ADR-0013)
Tree: a "Testbench" root with a test picker (remembered) next to the RTL tops; breadcrumb from `uvm_test_top`. Info panel for a component: class (declared and effective), kind, base chain, override, condition, source + Open in editor, ports with connections (click: go there), vif binding with "Show in RTL"; RTL interface instances bound to components list them with jump back. Search (Ctrl+K) includes components. Flags `--uvm DIR`, `--uvm-test NAME`, `--uvm-topology FILE` (watched; status strip says source, time and number of differences). Live editing, follow edits and moved blocks work as for modules (keyed by path).
Tests: test switch, vif jump both ways, overlay load/reload/remove, search a component, live edit adds an agent (NEW marker).
## Instance groups (ADR-0015)
Chevron click / double-click / Enter toggles a group; state in the session file. Multi-select blocks -> Group; Ungroup (auto: remembered dismissal; user: removed) in the project file `rtlv-layout.json`. Tree shows group nodes (collapsed by default); search reveals members. Scripted steps: `group=LABEL_OR_ID` (toggle), `groupsel=NAME1,NAME2,...` (create).
