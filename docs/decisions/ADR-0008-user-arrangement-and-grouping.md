# ADR-0008 Movable blocks, selection-to-rule, grouping suggestions, dense-wire merge
Accepted (user decisions, 2026-12-02). Amends 04, 05, 06.
- Blocks (and boundary tags) are draggable; wires reroute. Positions persist per module definition NAME in a project file `rtlv-layout.json`; all instances share it; stale names are ignored; "reset layout" restores auto.
- Project dir (layout file and workspace conventions): the design dir; for `--sv`, the filelist's dir, else the first source's dir; `--project DIR` overrides.
- Multi-select signals -> create bundle: the tool proposes a regex rule, previews matches (incl. extras/misses), saves to user or workspace conventions.
- Suggestions by shared prefix/suffix are proposed in a non-blocking panel; nothing changes until accepted; dismissals are remembered.
- Dense wires: more than 6 unbundled connections between the same two blocks (or a block and one boundary side) merge into one neutral thick wire "N signals", expandable. 6 or fewer stay individual. Named bundles take priority.
- (after T12) More than 6 boundary ports on one side also group when unwired ("18 inputs to logic"); modules with grouped boundaries get taller tags; "expand all" skips dense merges.
- (after T13) Suggestion dismissals are stored in the session file (personal), not the project. Large modules open at a readable zoom, cropped, inputs side first.
