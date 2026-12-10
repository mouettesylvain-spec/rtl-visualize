# 04 Heuristics (CONTRACT)  _(owner: heuristics-engineer · status: v1)_
Input: `ModuleDb` (+ child interfaces). Output: `BundledView` — groups with a `members` list so expansion is lossless:
`expand(collapse(x)) == x` is a tested invariant.
## Rules (priority order: user conventions > presets > auto-detect > generic)
1. **User/preset conventions** (below).
2. **Interface/struct collapse** (default ON): interface/struct-typed ports = one port with expandable fields; flattened struct-like signals follow rule 1/3.
3. **Auto bus detection**: shared prefix + known suffix set; indexed names `a_0..a_N` -> vector bundle.
4. **Parallel edges**: all connections between same (instance A, B) -> one edge with count badge.
5. **Global-net hiding**: nets fanning out to > K instances or matching global patterns (clk, rst*, scan_*) -> rails/tags.
6. **Pass-through chains**: assign-only nets collapsed.
## Conventions file `rtlv-conventions.toml` (schema_version=1; layers: built-in presets < user (~/.config/rtlv) < workspace)
```toml
schema_version = 1
[[bundle]]
name = "APB"
match = '^(?P<pfx>.*?)p(?P<sig>sel|enable|write|addr|wdata|rdata|ready|slverr|nse|strb|prot)$'
group_by = "pfx"        # captures that must be equal for signals to share a bundle
min_members = 3
required = ["sel","enable"]   # else flagged "incomplete"
roles = { master = ["sel","enable","write","addr","wdata","strb","prot","nse"], slave = ["rdata","ready","slverr"] }
color = "accent-apb"
```
- Matching is per **module definition** (cached with the DB key) via a precompiled `RegexSet`, not per instance.
- Conflicts: higher-priority layer wins; ties -> longest member set; a signal belongs to at most one bundle.
- Direction: derived from member port directions + `roles`; mixed directions allowed, shown as master/slave.
- Invalid regex/schema -> error with file:line, never panic; unknown keys warn.
- Presets shipped: APB(2-5, incl. nse), AHB(-Lite), AXI4/AXI4-Lite/AXI-Stream, ACE-lite, TileLink, Wishbone, RISC-V RVFI, debug (DMI), CSR bus.
## Required tests
Property: losslessness, no signal in two bundles, determinism. Golden: bundled views of APB/AXI/AHB/struct fixtures with prefixed names.
Unit: each preset on positive+negative names; incomplete-bundle flagging; config layering/priority; bad regex; perf (10k ports < 50 ms).
## Suggestions and rule inference (ADR-0008)
Suggest groups (>=3 unbundled, non-global signals) from shared prefix/suffix, ignoring direction affixes (`_i`,`_o`,`_ni`...). Never applied without acceptance.
Rule inference: from selected names + all module names, propose a valid `[[bundle]]` rule (with `sig` capture) matching the selection; report extras/misses; offer narrow (this prefix) and general (any prefix) forms.
Required tests: selection round-trips through TOML to exactly the reported matches; determinism; no suggestion contains bundled/global signals.

## Format-preserving edits (ADR-0012)
Insert, replace and remove one `[[bundle]]` block preserving all other bytes; refuse unparsable input.

## Instance groups (ADR-0015)
`instance_groups(&ModuleDb, &Conventions, &GroupPrefs)` and `instance_groups_with_defs(.., child_defs)` (caller passes child definition names; use this one when child dbs are loaded): auto groups by child definition (>= `[instance_groups] min_members`, default 8), user groups and dismissals from `GroupPrefs` (project file), label from common prefix/suffix. Required tests: determinism, lossless (each instance in at most one group), threshold and disable, user group precedence, dismissal, label patterns (`rvfi_csr_*_if`, `x[*]`, none), conventions parse errors, perf (10k instances < 50 ms).
