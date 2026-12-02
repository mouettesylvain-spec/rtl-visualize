# T3a handoff: rtlv-heur core view + conventions
**API** (`rtlv_heur`): `ConventionSet::{from_toml, merge(presets,user,workspace), empty, rules, warnings, fingerprint}` (blake3 `[u8;32]`), `builtin_presets()`, `PRESET_APB`, `ConventionError{line,message}`, `ConventionWarning`, `Rule`.
`build_view(&ModuleDb,&ConventionSet,&ViewOptions{apply_conventions,expand_all}) -> BundledView{items: Vec<PortItem>}`; `PortItem::{Single(PortId),Bundle(Bundle)}`; `Bundle{name,kind,role: Master|Slave|Mixed,members,incomplete,missing,origin{rule,priority},color}` with `expand()`; `BundledView::{bundles(),expand()}`.
**TOML as implemented**: `schema_version=1` (required), `[[bundle]]` keys `name, match, group_by, min_members (default 2), required, roles{master,slave}, color`. `match` must have a `sig` capture; `group_by` must name a capture (default `pfx` if present, else one group). Unknown keys -> warnings (best-effort line); bad TOML/regex/schema/min_members -> `ConventionError` with line.
**Semantics / assumptions**
- Layer priority preset 0 < user 1 < workspace 2; a same-`name` rule in a higher layer replaces the lower rule. Candidates sorted by (priority desc, member count desc, rule order, key); claimed ports are removed from later candidates, which are dropped if < min_members.
- Bundle `name` = group key with trailing `_ . -` trimmed (rule name if empty); `kind` = rule name. Bundle item sits at its first member's position.
- `BundledView::expand()` returns all ports sorted by PortId (original order), so expand(collapse(x)) == x.
- Role: per member, (master-sig & Output) or (slave-sig & Input) votes Master; reverse votes Slave; InOut/Ref/unlisted ignored; conflicting or no votes -> Mixed.
- Fingerprint covers rule content + layer priority, not warnings/comments.
**Open**: only APB preset (T3b adds rest). Rule count/ordering from `merge` is stable but depends on argument layering. Golden: tests/snapshots/t3a__apb_example.snap. Perf test 10k ports: limit 1s debug / 50ms release.
