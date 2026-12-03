# rtl-visualize

An interactive SystemVerilog RTL visualizer. [slang](https://github.com/MikePopoloski/slang) parses the
design, each unique module is stored in its own database, and a GPU-rendered infinite canvas lets you
move through the hierarchy.

**Status:** early development. It has been exercised on the small designs in `tests/fixtures/` and on
synthetic ones, on Linux under WSL2. Large real designs and other desktops are untested.

![Main view](docs/handoffs/img/t9b-main-dark.png)

## Requirements

- Rust 1.85 or newer (edition 2024)
- A `slang` binary (developed against slang 11). Point `RTLV_SLANG` at it:

  ```bash
  export RTLV_SLANG=/path/to/slang/build/bin/slang
  ```

- A Wayland or X11 desktop. For X11 on Ubuntu/Debian you may need `libxkbcommon-x11-0`.
  Under WSLg the app finds the Wayland socket itself and selects the D3D12 GPU driver.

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
rtlv-app --sv FILE... [-f FILELIST] [-I DIR] [-D NAME[=VAL]] --top TOP [--cache DIR] [--session FILE]
either form: [--project DIR]
```

For example:

```bash
cargo run --release -p rtlv-app -- --sv -f files.f -I include --top my_top --cache .rtlv-cache
```

The build is incremental when you reuse the same cache directory. Without `--cache`, a directory under
the system temp directory is chosen from the command line arguments. There is no file-open dialog yet.

## Using the viewer

| Action | Control |
|---|---|
| Pan | Drag empty canvas, or arrow keys |
| Move a block or boundary tag | Drag it; `Ctrl+Z` undoes |
| Select signals | `Ctrl`/`Shift`-click ports or wires, `Shift`-drag a box |
| Zoom | Scroll wheel, pinch, `+` / `-` |
| Fit to window | `F` |
| Enter a module | Double-click, `Enter`, or keep zooming in |
| Go up | `Backspace`, zoom out, or the breadcrumb |
| Search | `Ctrl+K` |
| Fullscreen | `F11` |
| Close a dialog, selection, trace or palette | `Esc` |

- **Hierarchy tree** (left) and **info panel** (right): parameters, ports, bundles, source file and line.
- **Bundles:** signals following a protocol or naming convention are drawn as one thick wire labelled
  like `APB · 7`. Expand a bundle to see its signals.
- **Signal trace:** click a wire, port or bundle to see what drives it and what reads it. Click a row to
  go there. Tick the downstream option to also highlight what it reaches through assigns and logic.
- **`ƒ` tags:** the pin is connected through internal logic (`assign`, process or expression). `const`
  marks a tie-off.
- **View menu:** theme (system, light, dark), raw and global signals, expand or collapse all bundles,
  and the convention editor; undo or reset the layout.

- **Create bundle:** with signals selected, the app proposes naming rules (regex) with their matches,
  extras and misses, and saves the chosen one to your user or workspace conventions.
- **Suggestions** (info panel): ports of a module with similar names. Preview, accept or dismiss;
  nothing changes until you accept.
- **Large modules** open at a readable zoom with the inputs in view; `F` shows everything.

## Project directory

Moved blocks are saved in `rtlv-layout.json` and workspace conventions in `rtlv-conventions.toml`, both
in the project directory: the design directory, or with `--sv` the directory of the file list (else of
the first source file). `--project DIR` chooses another one.

## Naming conventions

Presets cover common buses (APB, AHB, AXI4, AXI4-Lite, AXI-Stream and others). Add your own in the
convention editor or in `rtlv-conventions.toml`. Layers, from lowest to highest priority: built-in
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
| `RTLV_DECORATIONS=system` | Under WSLg, use the system window frame instead of the app's own |

## Known limitations

- Expressions are not stored, so a one-operand assign such as `pc + 4` or `~a` can be drawn as a
  direct wire.
- Tracing does not walk backward through the logic that feeds a signal.
- Search only covers modules in views already loaded.
- Performance on large real designs has not been measured.

## Development

```bash
scripts/check.sh            # fmt, clippy -D warnings, tests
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
| `rtlv-cli` | `rtlv` command line tool |
| `rtlv-bench` | Benchmarks and cross-crate tests |

Specifications are in [`docs/`](docs/), decisions in [`docs/decisions/`](docs/decisions/) and the task
board in [`docs/tasks/BOARD.md`](docs/tasks/BOARD.md).

## Fonts

The bundled Lato and DejaVu Sans Mono fonts keep their own licences, included in the `assets/`
directories.
