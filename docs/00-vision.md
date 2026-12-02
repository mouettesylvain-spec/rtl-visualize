# 00 Vision  _(owner: orchestrator · status: v1 — user decisions folded in)_
## Goal
Understand large RTL quickly: open a design, glide through hierarchy, see structure not clutter, click anything to get facts.
## Target design
A full RISC-V CPU with custom extensions (multi-100k lines, thousands of instances, AMBA-style buses, structs/interfaces).
## Must
- Parse SystemVerilog via slang (no custom parser).
- Hierarchical compile: each unique module (definition + parameter set) is a separate DB; parents link children by hash.
- **Signal-level connectivity** (nets, bit-slice connections, drivers/loads) stored efficiently (see 02); never flattened eagerly.
- Declutter by heuristics, always reversible (expand to raw):
  - interfaces and structs **collapsed by default**, expandable per port or globally;
  - **user-definable naming conventions** that collapse signals (e.g. APB `*psel, *penable, *pnse…`); presets for common AMBA buses (04);
  - bus bundling, parallel-edge merging, clk/rst global hiding.
- Fluid navigation: continuous semantic zoom that "dives" through layered hierarchy; no page loads.
- Click instance/module → panel: resolved parameters, source file:line, ports, instance path, child count, DB key.
- **Light and dark themes** (plus follow-system).
- **Every feature ships with a robust test suite** (policy in 07; no task is DONE without it).
## Non-goals (v1)
Simulation, waveforms, editing RTL, gate-level netlists >10M cells, expression-level dataflow.
## Perf budgets
Cold build 300k-line design < 90 s (parallel per module) · leaf-only change rebuild < 5 s · open cached DB < 2 s ·
60 fps pan/zoom with ≤100k visible primitives · per-module layout < 200 ms for 500 children · signal trace across hierarchy < 100 ms.
## Open (non-blocking)
Parent-layer look when diving: default = faded translucent layer + depth fog (ADR-0004; revisit after first render prototype).
