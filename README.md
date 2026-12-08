# rtl-visualize

An interactive SystemVerilog RTL visualizer. [slang](https://github.com/MikePopoloski/slang) parses the
design, each unique module is stored in its own database, and a GPU-rendered infinite canvas lets you
move through the hierarchy.

**Status:** early development. It has been exercised on the small designs in `tests/fixtures/` and on
synthetic ones, on Linux under WSL2. Large real designs and other desktops are untested.

![Main view](docs/handoffs/img/t9b-main-dark.png)

## Features

The clips below were recorded from the real window on the `mini_riscv` fixture with the app's own
scripted driver (`--script`). Click a clip for the MP4.

### Semantic zoom through the hierarchy

Zoom in until a module's text is readable and keep going to enter it. `Backspace` or the breadcrumb goes
back up, `F` fits, and `Ctrl+K` opens the search.

[![Zooming into the hierarchy](docs/media/navigate.gif)](docs/media/navigate.mp4)

### Live editing: the diagram follows your saves

Save a source file and the view rebuilds in place. Additions are marked **NEW**, and the **+N items**
chip frames them. If a half-written edit would remove instances or nets, the update is held back: the
last good view stays and the problems list points at the errors. Once the file builds, the view jumps
to the edited place. See [Update on save](#update-on-save) and [Following your edits](#following-your-edits).

[![Live editing](docs/media/live-edit.gif)](docs/media/live-edit.mp4)

### Signal panel: code and trace

Click a wire, pin or net to highlight it through the hierarchy. **Code** lists every declaration,
driver, reader and pin connection with its source line. **Drivers and loads** is the trace, optionally
extended downstream through logic. See [The signal panel](#the-signal-panel).

[![Signal trace](docs/media/signal-trace.gif)](docs/media/signal-trace.mp4)

### Issues: unconnected and unused signals

Markers on the canvas flag open, undriven or unread items. The **Issues** tab lists them for the module
or for the whole design, and clicking one goes to it. See [Unconnected items](#unconnected-items).

[![Issues list](docs/media/issues.gif)](docs/media/issues.mp4)

### Bundles, suggestions and conventions

Related signals are drawn as one thick bundle. The app suggests groupings based on similar port names,
and you can preview one before accepting it into your workspace or user conventions. The **Conventions**
window manages your rules and the built-in bus presets (APB, AHB, AXI and others). See
[Naming conventions](#naming-conventions).

[![Bundles and conventions](docs/media/bundles.gif)](docs/media/bundles.mp4)

### Also

- **Editor integration:** open any source line in VS Code, Neovim or a custom command. The Neovim and
  VS Code plugins tell the viewer where your cursor is ([Editor plugins](#editor-plugins)).
- **Movable blocks** with undo, saved per project; the layout stays stable across edits and expanded
  bundles.
- **Optional C++ slang helper** for much faster parsing of large designs
  ([below](#the-faster-slang-helper-optional)).
- **Incremental, cached builds**, one database per module; the `rtlv` command line tool builds and
  inspects them.

## Requirements

- Rust 1.89 or newer (edition 2024)
- A `slang` binary (developed against slang 11). Point `RTLV_SLANG` at it:

  ```bash
  export RTLV_SLANG=/path/to/slang/build/bin/slang
  ```

- A Wayland or X11 desktop. For X11 on Ubuntu/Debian you may need `libxkbcommon-x11-0`.
  Under WSLg the app finds the Wayland socket itself and selects the D3D12 GPU driver.

## The faster slang helper (optional)

`rtlv-slang` is a small C++ program linked against your slang build that writes the same AST much
faster on large designs. `cargo build` does not need it.

```bash
scripts/build_helper.sh                 # needs cmake and a C++ compiler; Linux
RTLV_SLANG_BUILD=/path/to/slang/build scripts/build_helper.sh
```

It builds `target/rtlv-slang/rtlv-slang`, which the viewer and `rtlv` pick up by themselves (also an
`rtlv-slang` next to the executable). `RTLV_SLANG_HELPER=/path` chooses one, `RTLV_SLANG_HELPER=off`
disables it. If it cannot be used (for example another slang version), stock slang runs instead and
the strip under the canvas says why. Rebuild it after updating slang.

## Quick start

From the repository root:

```bash
cargo run --release -p rtlv-app -- --sv tests/fixtures/mini_riscv/*.sv --top rv_top
```

Other sample designs:

```bash
cargo run --release -p rtlv-app -- --sv tests/fixtures/hier.sv --top top
cargo run --release -p rtlv-app -- --sv tests/fixtures/axi_ahb/axi_ahb.sv --top ax_top
```

## Opening your own design

```text
rtlv-app <design_dir|index.json> [--session FILE]
rtlv-app --sv FILE... [-f FILELIST] [-I DIR] [-D NAME[=VAL]] --top TOP [--cache DIR] [--no-watch] [--session FILE]
either form: [--project DIR]
```

For example:

```bash
cargo run --release -p rtlv-app -- --sv -f files.f -I include --top my_top --cache .rtlv-cache
```

The build is incremental when you reuse the same cache directory. Without `--cache`, a directory under
the system temp directory is chosen from the command line arguments. There is no file-open dialog yet.

## Update on save

With `--sv` (or `-f`) the view follows your sources: save a file and the diagram updates, keeping your
place, selection, trace and moved blocks (matched by name; if what you looked at is gone, the nearest
surviving parent is shown and the status bar says so). Saving is what counts: unsaved editor buffers are
not read. Prebuilt design directories are not watched. Turn it off with `--no-watch` or **View > Update
on save**.

The strip under the canvas shows what is going on:

- **building** with the elapsed time, and a cancel button;
- **errors and warnings**: click the count for the list, click a line to open it in your editor;
- **partial**: the sources have errors but nothing disappeared, so the new version is shown;
- **update held back**: the half-edited sources would lose instances, ports, nets or connections, or a
  top module. The last good view stays; **Show anyway** shows what could be recovered;
- **build failed**: the last good view stays (or, if there never was one, the errors are shown) until
  a save builds again;
- **not in the filelist**: a new `.sv` / `.v` file appeared next to your sources. It is never added by
  itself; **Add for this session** compiles it until the viewer is closed;
- which slang is in use, and why a fallback happened.

Saves are picked up through file notifications; files under `/mnt/` (Windows drives under WSL) are
polled twice a second, as is everything with `RTLV_WATCH=poll`. The cache directory holds one
sub-directory per build (`gen-N`); a second viewer on the same cache builds into `<cache>.<pid>`.

## Following your edits

After a save the viewer shows what changed, unless you are busy in it:

- additions are marked **NEW** for a few seconds and framed at a readable zoom; a **+N items** chip
  offers **Show** to get back to them;
- **Follow edits** (**View** menu, on by default, remembered): if the module on screen was not edited,
  the view goes to the edited one (the one your editor's cursor is in when a plugin says so), to the
  instance nearest to where you are. Saving a header or package moves nothing;
- the view is left alone for 5 s after your last click, scroll or key press in the viewer, while you
  drag, trace a signal, search or have a dialog open, and with follow off. The chip then offers it.

**Modules the top does not instantiate** become viewable as you write them: modules declared in a file
saved (or added) while the viewer runs are elaborated on their own and listed under **Not
instantiated** in the hierarchy tree. A module that cannot stand alone (for example a parameter without
a default) is listed there with slang's reason. A brand-new file still needs **Add for this session**
or an entry in your file list.

## Editor plugins

The plugins tell a running viewer where you are, on save and on request ("show this module"). They run
`rtlv notify`; the viewer rebuilds because it watches the files, with or without them. Install the tool
first, on the machine that has the sources (under WSL: inside WSL):

```bash
cargo install --path crates/rtlv-cli        # puts `rtlv` in ~/.cargo/bin
```

```text
rtlv notify --file FILE [--line N] [--nvim-server ADDR] [--show]
```

It reaches the viewer of the same user that watches the file, through a socket in
`$XDG_RUNTIME_DIR/rtlv/`, and does nothing (successfully) when there is none. Only viewers started with
`--sv` / `-f` listen.

**Neovim** (`editors/nvim`): add the directory to your runtime path, for example with lazy.nvim
`{ dir = "/path/to/rtl-visualize/editors/nvim" }`, or in `init.lua`:

```lua
vim.opt.runtimepath:prepend("/path/to/rtl-visualize/editors/nvim")
-- vim.g.rtlv_cmd = "/home/me/.cargo/bin/rtlv"   -- if `rtlv` is not on the PATH
-- vim.g.rtlv_notify_on_save = false             -- only :RtlvShow
```

Saving a `.sv`, `.svh`, `.v` or `.vh` file notifies; `:RtlvShow` shows the module under the cursor.
Neovim also sends its server address, so the viewer's "Open in editor" (Neovim preset, without a
configured `nvim_server`) opens in the Neovim you last saved from.

**VS Code** (`editors/vscode`, plain JavaScript, nothing to build): in a Remote-WSL window run
**Developer: Install Extension from Location...** from the command palette and pick the
`editors/vscode` directory. It runs on the WSL side. Settings: `rtlv.path` (if `rtlv` is not on the
PATH of the VS Code server), `rtlv.notifyOnSave`. The command is **rtlv: Show This Module** (also in the
editor's context menu). The extension has only been run under Node with a stand-in for VS Code, not in
VS Code itself.

## Using the viewer

| Action | Control |
|---|---|
| Pan | Drag empty canvas, or arrow keys |
| Move a block or boundary tag | Drag it; `Ctrl+Z` undoes |
| Select signals | `Ctrl`/`Shift`-click ports or wires, `Shift`-drag a box |
| Zoom | Scroll wheel, pinch, `+` / `-` |
| Fit to window | `F` |
| Enter a module | Double-click, `Enter`, or keep zooming into it (modules with instances) |
| Go up | `Backspace`, zoom out, or the breadcrumb |
| Search | `Ctrl+K` |
| Fullscreen | `F11` |
| Close a dialog, selection, trace or palette | `Esc` |

- **Hierarchy tree** (left) and **info panel** (right): parameters, ports, bundles, source file and line.
- **Bundles:** signals following a protocol or naming convention are drawn as one thick wire labelled
  like `APB · 7`. Expand a bundle to see its signals.
- **Signal panel:** click a wire, pin, port, rail or unused signal, or choose a net in the search
  (`Ctrl+K`), to see the signal's code and trace it; see below.
- **Zooming in** enters a module once its text is readable. A tall module can first be read and panned;
  keep scrolling to enter it when the hint says so.
- **Open in editor** (info panel, signal panel and Issues list) opens the source at its line; see below.
- **`ƒ` tags:** the pin is connected through internal logic (`assign`, process or expression). `const`
  marks a tie-off.
- **View menu:** theme (system, light, dark), raw (no bundling), unconnected markers, clock/reset as
  rails, expand or
  collapse all bundles, the conventions window, the editor to open sources in; undo or reset the layout.

- **Create bundle:** with signals selected, the app proposes naming rules (regex) with their matches,
  extras and misses, and saves the chosen one to your user or workspace conventions.
- **Suggestions** (info panel): ports of a module with similar names. Preview, accept or dismiss;
  nothing changes until you accept.
- **Large modules** open at a readable zoom with the inputs in view; `F` shows everything.

## The signal panel

Clicking a signal lights its wires and opens a panel under the canvas.

- **Code** lists every use of the signal in the sources, grouped by instance as the signal passes up and
  down the hierarchy, then as **Declaration**, **Drivers**, **Readers**, **Pin connections** and **Other
  uses** (uses the analysis does not interpret, such as `$bits(x)`). Each entry shows its source line
  with the use highlighted (inside a macro: the whole invocation) and the bits it covers, if not all.
  Click the line to open it in your editor; **on canvas** goes to the place in the diagram.
- **Drivers and loads** is the trace: click a row to go there. A driver row points at the statement
  that drives the signal.
- A bundle or a thick wire carries several signals: pick one under **Signals in this wire**.
- Tick the downstream option to also highlight what the signal reaches through assigns and logic.
- A line of a file saved since the design on screen was built is marked **file changed since build**
  (while an update is held back, or for an already built design). The mark goes with the next good
  build.

## Unconnected items

| Marker | Meaning |
|---|---|
| Triangle | Warning: an input is open or undriven, or a net or output is read but never driven |
| Diamond | Note: an output is open or unread, or an input port or net is never read |
| Hollow | Only part of the item (some bits or some bundle members) |

Signals that nothing else in the drawing shows appear as small labelled stubs under the diagram; many
are merged into one **unused signals** tag, which expands from its signal panel, or by going to one of
them in the Issues list. Hover a marker for what it means. The **Issues** tab of the right panel lists these items for the module on screen or
for the **whole design** (each module once), warnings first. Clicking one goes there, expands whatever
hides it and highlights it; `Esc` removes the highlight. Modules the analysis could not cover
completely are not reported on, and the list says so. **View > Unconnected markers** (remembered) turns
markers, stubs and the list off.

## Stable layout

When bundles are expanded or a saved edit is drawn, boxes keep their previous order where possible, so
the drawing can differ from what a fresh start would produce. **Reset layout** (shown over the canvas
when there is something to reset) returns the module on screen to the plain automatic layout and
forgets moved blocks.

## Project directory

Moved blocks are saved in `rtlv-layout.json` and workspace conventions in `rtlv-conventions.toml`, both
in the project directory: the design directory, or with `--sv` the directory of the file list (else of
the first source file). `--project DIR` chooses another one.

## Open in editor

Pick VS Code, Neovim or Custom in the View menu. The settings are in `~/.config/rtlv/editor.toml`:

```toml
editor = "vscode"                  # vscode | neovim | custom
nvim_server = "/tmp/nvim.sock"     # neovim; without it, $NVIM (set inside a Neovim terminal)
custom = ["emacsclient", "-n", "+{line}:{col}", "{file}"]
```

The command is run directly, without a shell. VS Code runs `code -g file:line:col` (under WSL, start the
viewer from a Remote-WSL setup so that `code` is on the path); Neovim is told through its server
address. Relative source paths are resolved against the directory the design was built from (for an
already built design: the current directory, then the design directory and its parents). If opening
fails, the location is copied and the reason shown.

## Naming conventions

Presets cover common buses (APB, AHB, AXI4, AXI4-Lite, AXI-Stream and others). Add your own in the
conventions window or in `rtlv-conventions.toml`. Layers, from lowest to highest priority: built-in
presets, user (`~/.config/rtlv/`), workspace (the project directory, see above; a file left in an old
cache directory is still read while the project has none).

```toml
schema_version = 1

[[bundle]]
name = "APB"
match = '^(?P<pfx>.*?)p(?P<sig>sel|enable|write|addr|wdata|rdata|ready|slverr)$'
group_by = "pfx"
min_members = 3
required = ["sel", "enable"]
roles = { master = ["sel", "enable", "write", "addr", "wdata"], slave = ["rdata", "ready", "slverr"] }
color = "accent-apb"
```

Open **View > Conventions window** (a window of its own) to manage them:

- **Workspace** and **User** tabs: the rules of each file. Select one to see where it is written, whether
  it is in effect (and which rule wins if not) and what it groups on the current module. Create, edit,
  delete, copy or move rules; import and export TOML (import replaces rules of the same name and adds
  the others).
- **Presets** (read-only): pattern, roles and TOML of each, with copy to user or workspace.
- **Raw file**: the text of a file, with parse errors as `file:line`.
- **Dismissed**: suggestions you dismissed, to restore.

A change rewrites only the `[[bundle]]` block concerned; comments and everything else stay as written.
**Undo** takes back changes (unless the file has changed since). Each write first copies the file to
`<name>.bak`, deleting asks first, and a file that does not parse is never written. Files changed in
another program are loaded again; if the rule you are editing changed and you have unsaved changes, you
choose which version to keep.

See [`docs/04-heuristics.md`](docs/04-heuristics.md).

## Command line tool

```bash
cargo run --release -p rtlv-cli -- build tests/fixtures/hier.sv --top top --cache .rtlv-cache
cargo run --release -p rtlv-cli -- inspect .rtlv-cache
cargo run --release -p rtlv-cli -- help
```

## Environment variables

| Variable | Effect |
|---|---|
| `RTLV_SLANG` | Path to the slang binary |
| `RTLV_SLANG_HELPER` | Path to `rtlv-slang`, or `off` |
| `RTLV_SLANG_BUILD` | slang build directory used by `scripts/build_helper.sh` |
| `RTLV_WATCH=poll` | Poll for saved files instead of using file notifications |
| `XDG_RUNTIME_DIR` | Where viewers listen for editor notifications (`rtlv/` inside it) |
| `RTLV_DECORATIONS=system` | Under WSLg, use the system window frame instead of the app's own |
| `RTLV_SLANG_MAX_MEMORY_MB`, `RTLV_SLANG_TIMEOUT_SECS` | Limits on a slang run (`off` disables) |

## Known limitations

- Expressions are not stored, so a one-operand assign such as `pc + 4` or `~a` can be drawn as a
  direct wire.
- Tracing does not walk backward through the logic that feeds a signal.
- Search only covers modules in views already loaded.
- Performance on large real designs has not been measured.

## Development

```bash
scripts/check.sh            # fmt, clippy -D warnings, tests
scripts/check.sh --helper   # also build rtlv-slang and compare it with stock slang
scripts/check.sh --bench    # also run the benchmark smoke test
scripts/validate_fixtures.sh
```

Tests that need slang skip with a message when it is not available.

| Crate | Role |
|---|---|
| `rtlv-db` | Per-module database types, serialization, linking, trace |
| `rtlv-frontend` | Runs slang and builds the database incrementally |
| `rtlv-heur` | Bundling conventions and decluttering |
| `rtlv-layout` | Layered layout and edge routing |
| `rtlv-render` | wgpu renderer, camera, level of detail |
| `rtlv-scene` | Turns the database, heuristics and layout into a scene |
| `rtlv-app` | Desktop UI (egui) |
| `rtlv-cli` | `rtlv` command line tool, and the notification socket |
| `rtlv-bench` | Benchmarks and cross-crate tests |

Specifications are in [`docs/`](docs/), decisions in [`docs/decisions/`](docs/decisions/) and the task
board in [`docs/tasks/BOARD.md`](docs/tasks/BOARD.md).

## Fonts

The bundled Lato and DejaVu Sans Mono fonts keep their own licences, included in the `assets/`
directories.
