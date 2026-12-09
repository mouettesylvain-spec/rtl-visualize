# ADR-0014 Interface member connections
Accepted (orchestrator, 2026-12-09, user asked for T48-T50). Amends 02 (schema v8), 03, 05.
## Problem
Testbench tops connect the DUT to *members* of sibling interface instances (`.debug_req_i(dut_if.debug_req)`, `assign rvfi_csr_x_if[i].rdata = rvfi_if.rvfi_csr_o.x.rdata`). These are not stored, so interface instances show as isolated boxes (only their `clk` port is connected, drawn as a clock stub).
## Decision
- Database: a module gets one net per used (interface instance, member) pair, kind `IfaceMember{inst: InstId, member: StrId}`, name `<inst gen_path>.<member>` (e.g. `dut_if.debug_req`, `rvfi_csr_fflags_if[0].rvfi_csr_rdata`), type/width of the member, loc of the first use. Nested member paths (`i.sub.m`, struct fields `i.s.f`) anchor on the instance with the full member text; field selects become slices when they are packed, else the whole member. Uses go through the existing tables: connections (port connected to the member), drivers/flow edges (assigns, processes), references (ADR-0011). Instance arrays: element instances (`x_if[0]`, T48 names) are separate instances; a member use with a constant index binds to that element, a genvar loop index binds per generate-block element, a dynamic index stays a `DynamicIndex` flag.
- Scope: members of interface instances in the *same* module only (sibling). Hierarchical references further away (`a.b.c.sig`) and virtual interface handles in classes are unchanged (not connectivity).
- Connectivity (ADR-0011): an `IfaceMember` net is never reported undriven/unread/unused (the interface body is the other side).
- Trace/references: following an `IfaceMember` net continues into the interface instance at net `member` (like crossing a port), so a signal trace goes DUT pin -> interface member -> other readers/drivers of that member.
- View (05): an `IfaceMember` net is a normal wire whose far end is a *member pin* on the interface instance box, labelled with the member text; member pins are added after the interface's real ports, styled as member pins (same pin shape, label in the secondary text colour), and bundle by the existing heuristics like ports. Interface boxes therefore connect to the DUT. Clock/reset stubs unchanged.
- Schema v8; other crates' goldens updated by their owners.
## Consequences
Testbench tops (ibex, CVA6) show DUT <-> interface wiring. Live builds: a member net changes only the parent module. The interface's own definition is unchanged (members are found in its existing nets).
