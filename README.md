# rtl-visualize

An interactive SystemVerilog RTL visualizer. [slang](https://github.com/MikePopoloski/slang) parses the
design, each unique module is stored in its own database, and a GPU-rendered infinite canvas lets you
glide through the hierarchy: zoom into a module to enter it, click a wire to trace it, and watch the
diagram follow your saves. **Status:** early development.

**Documentation: <https://mouettesylvain-spec.github.io/rtl-visualize/>**

[![rtl-visualize: diving into a design, tracing a signal, the UVM view (click for the clip)](site/media/hero.png)](site/media/hero.mp4)

## Features

- **Semantic zoom** through the hierarchy, with search (`Ctrl+K`), breadcrumbs and a hierarchy tree.
- **Signal panel:** every declaration, driver, reader and pin of a signal, traced across the hierarchy.
- **Live editing:** save a file and the view rebuilds in place; VS Code and Neovim plugins, open in editor.
- **Bundles and conventions:** APB/AHB/AXI presets and your own naming rules; collapsible instance groups.
- **UVM testbench view:** the UVM 1.2 component tree with TLM connections, checked against a simulator dump.
- **Issues:** unconnected, undriven and unread signals marked on the canvas and listed.

## Quick start

```bash
git clone https://github.com/mouettesylvain-spec/rtl-visualize.git && cd rtl-visualize
export RTLV_SLANG=/path/to/slang/build/bin/slang      # slang 11
cargo run --release -p rtlv-app -- --sv tests/fixtures/mini_riscv/*.sv --top rv_top
cargo run --release -p rtlv-app -- --sv -f files.f -I include --top my_top   # your design
```

**Tested on** RHEL 8 first, then Alma/Rocky 8-9, CentOS Stream 9-10, Fedora, Debian, Ubuntu, openSUSE,
Arch and WSL2 + WSLg (17 images; portable bundle for any x86_64 Linux with glibc 2.28 or newer).

Everything else (installing the bundle, the slang helper, editor plugins, conventions, the UVM dump
package, command line and environment variables, platforms, limitations, development) is on the
[documentation site](https://mouettesylvain-spec.github.io/rtl-visualize/), built from [`site/`](site/).

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
The bundled Lato and DejaVu Sans Mono fonts keep their own licences, included in the `assets/`
directories.
