# 05 Layout & render (CONTRACT)  _(owner: layout/render-engineer · status: DRAFT v0)_
## Layer model (2.5D)
Hierarchy depth = z-layer. Current focus module is the front layer; its children are boxes. Camera zooming into a box makes it the new front layer
(parent fades back with depth fog/blur, remains as translucent context beneath). Zoom out reverses it. Continuous, animated, no discrete page switches.
## Semantic zoom / LOD
Far: name + color-coded box. Mid: ports bundles + bundled edges. Near: individual ports, widths, param chips. Text only when ≥ N px.
## Layout
Layered (Sugiyama-style) left→right per module; ports on left (in) / right (out) edges; orthogonal edge routing; cached per ModuleKey (reuse for all instances).
Computed async per module; result `Placed { rects, ports, edges(polyline) }`.
## Rendering
wgpu instanced rounded-rects, text rasterised at on-screen size (bundled Lato + DejaVu Sans Mono), line strips with glow; flat camera by default (tilt 0°, ADR-0007), depth via shadow/fade/parallax; picking via id buffer.
## Style tokens (TO DEFINE with user)
dark theme, cards accented per module definition, glow on hover/select, subtle depth fog, 60 fps target.
## Open
Edge routing library vs own; text rendering crate; how to handle 1000+ children in one module (grid-pack / clustering).

## Themes (v1)
Token set `Theme {bg, surface, text, text_dim, wire, wire_dim, accent[depth 0..7], bundle_accents, select, hover, fog}`; two built-ins (light, dark) + follow-system.
Rules: text/wire contrast >= WCAG AA against bg (unit-tested for both themes); depth fog lerps toward bg per theme; glow disabled in light (uses soft shadow).
## Edge LOD
Far: none/aggregate; mid: bundled edges with count; near: signal-level edges for unbundled nets. A collapsed bundle (protocol, struct, bus) connection is exactly one thick wire with label + count at every LOD; member wires only when expanded (ADR-0007). Bundles and collapsed structs expand with animated transition.
## Canvas quality (ADR-0007)
Infinite pannable/zoomable canvas with background grid; inertial pan, cursor-anchored smooth zoom, animated dive/up/fit/expand.
Text: anti-aliased and sharp at any zoom/DPI; no label overlaps another label or leaves its box (fit, ellipsize or hide). MSAA or analytic AA on all edges.
## Required tests
Layout: golden placement on fixtures, determinism, no overlaps, port ordering, 500-child time budget. Render: headless wgpu snapshot per theme, picking id correctness, LOD thresholds, camera dive animation endpoints.
Also: label non-overlap on fixtures at several zoom levels; one wire per collapsed bundle connection; motion converges and then stops requesting repaints.
LOD thresholds: Mid 70, Near 120 logical px; far shows faint wires and may hide a wire label that would collide (ADR-0007).
Glue logic: pins connected only through logic show a dashed `ƒ net` / `const` / `expr` stub; a single bundle member wired to a plain port gets its own named pin and a neutral wire (ADR-0007).
## Manual arrangement and density (ADR-0008)
Layout accepts fixed node positions and reroutes wires around them; the rest stays auto. Dense merge: >6 unbundled connections between a block pair (or block and boundary side) = one "N signals" wire, expandable.
Long parameter values/types are summarized on cards. Tests: moved nodes keep position and wires stay attached and orthogonal; merge threshold 6/7; reroute time budget.

## Live updates (ADR-0009)
A new scene of the same module morphs; a surviving item can be held fixed on screen; added items can be framed and marked "new". Layout may take previous layer/order as a hint; same input and hint give the same output.

## Unconnected markers (ADR-0011)
Triangle = warning (open/undriven), diamond = info (unread/unused), hollow = part of the item. Nets nothing else shows are stubs in rows below the layout (nothing else moves), merged above 6. One scene option toggles markers and stubs.

## Testbench view (ADR-0013)
`rtlv-scene` builds a scene for a component of a `ComponentTree` like for a module: child components as boxes with kind badge and kind accent (theme tokens `tb_kind[TEST, ENV, AGT, DRV, MON, SQR, SB, SUB, FIFO, COMP]`, AA contrast both themes), TLM ports as pins (left: data in; right: data out, using edge flow), connections as wires in data-flow direction coloured by family; deeper connections lifted to the child box (pin label `mon.ap`); boundary tags for connections leaving the focus component. Conditional = dashed outline, Unknown name italic, unknown-count loop = stacked box `name[*]`; overlay StaticOnly faded+dashed, RuntimeOnly dotted + "sim" badge, class chip when run-time class differs. Same layout, LOD, motion, "new" markers and stable-layout hints as modules (keyed by component path).
Tests: golden placement for `uvm_apb` env/agent levels, flow direction, lifted connections, status styles in both themes (snapshot).
## Interface member pins (ADR-0014)
`IfaceMember` nets end on member pins of the interface instance box (after real ports, label = member text in the secondary text colour), routed and bundled like port wires; trace/selection highlight them as wires.
## Instance groups (ADR-0015)
Collapsed group = one box (label, `×N <def>`, chevron) with the union of member pins and merged wires; expanded = framed region, members in a sqrt(N)-column grid in natural order, outside wires enter at the frame edge. Trace/selection of a member highlights the collapsed box. Group box positions persist by group id.
