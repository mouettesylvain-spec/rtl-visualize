#!/usr/bin/env bash
# Regenerate the docs-site media (site/media/*.mp4, *.png) from the real window with the app's
# scripted driver (`--script`, frames via `shot=` steps).
#   scripts/record_demo.sh [CLIP...]     # default: all clips and galleries
#   scripts/record_demo.sh --list | --manifest
# Needs a desktop session (Wayland or X11), slang ($RTLV_SLANG), for the UVM clips UVM 1.2
# ($RTLV_UVM_HOME, default ~/uvm-1.2), for the real-world clips ibex ($RTLV_IBEX_REPO, default
# ~/rtl-designs/ibex) and CVA6 ($RTLV_CVA6_REPO, default ~/rtl-designs/cva6); clips whose design
# is missing are skipped. Encoding needs an ffmpeg with libx264: $FFMPEG, else `ffmpeg` on the
# PATH, else one is fetched into the temp dir with `pip install imageio-ffmpeg`.
# Everything runs in a fresh temp dir with its own XDG_CONFIG_HOME / XDG_CACHE_HOME /
# XDG_RUNTIME_DIR (~/.config/rtlv is never touched); the designs are only read. Sources are
# copied into that temp dir and named by relative paths, so no frame shows a
# local absolute path. Output: $RTLV_MEDIA_OUT (default site/media). Keep the temp dir with
# RTLV_MEDIA_KEEP=1 (frames, logs).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${RTLV_MEDIA_OUT:-$ROOT/site/media}"
APP="$ROOT/target/release/rtlv-app"
FPS=10
SIZE=1280x800
UVM_HOME="${RTLV_UVM_HOME:-$HOME/uvm-1.2}"
IBEX="${RTLV_IBEX_REPO:-$HOME/rtl-designs/ibex}"
CVA6="${RTLV_CVA6_REPO:-$HOME/rtl-designs/cva6}"
export RTLV_SLANG="${RTLV_SLANG:-slang}"

ALL=(navigate search trace bundles dense issues live-edit arrange conventions themes
  uvm-tree uvm-overlay uvm-ibex iface-members groups hero
  gallery-getting-started gallery-uvm gallery-groups)
if [ "${1:-}" = "--list" ]; then printf '%s\n' "${ALL[@]}"; exit 0; fi
CLIPS=("$@")
if [ "${1:-}" = "--manifest" ]; then CLIPS=(); fi   # only rewrite MANIFEST.md
[ $# -gt 0 ] || CLIPS=("${ALL[@]}")

WORK="$(mktemp -d "${TMPDIR:-/tmp}/rtlv-demo.XXXXXX")"
if [ "${RTLV_MEDIA_KEEP:-0}" = 1 ]; then echo "work dir: $WORK"; else trap 'rm -rf "$WORK"' EXIT; fi
mkdir -p "$OUT"

[ -x "$APP" ] || cargo build --release -q -p rtlv-app -p rtlv-cli --manifest-path "$ROOT/Cargo.toml"

# --- ffmpeg with libx264 ---------------------------------------------------------------------
has_x264() { "$1" -hide_banner -encoders 2>/dev/null | grep libx264 >/dev/null; }
if [ -n "${FFMPEG:-}" ] && has_x264 "$FFMPEG"; then :
elif command -v ffmpeg >/dev/null && has_x264 ffmpeg; then FFMPEG=ffmpeg
else
  echo "fetching an ffmpeg with libx264 (imageio-ffmpeg) into the temp dir" >&2
  python3 -m venv "$WORK/venv"
  "$WORK/venv/bin/pip" install -q imageio-ffmpeg
  FFMPEG="$("$WORK/venv/bin/python" -I -c 'import imageio_ffmpeg as f; print(f.get_ffmpeg_exe())')"
  has_x264 "$FFMPEG" || { echo "no ffmpeg with libx264" >&2; exit 2; }
fi

# --- stage: copies of every source, named relative to the stage ------------------------------
# The databases keep canonical source paths and the app shows them relative to its working
# directory, so the designs are copied (not linked) under the stage and the app runs there.
STAGE="$WORK/stage"
mkdir -p "$STAGE/tests"
copy() { [ -e "$STAGE/$2" ] || rsync -a --exclude=.git "$1/" "$STAGE/$2/"; }
copy "$ROOT/tests/fixtures" tests/fixtures
# `need uvm|ibex|cva6` stages a design for a clip, or says why the clip is skipped.
need() {
  case "$1" in
    uvm) [ -f "$UVM_HOME/src/uvm_pkg.sv" ] && copy "$UVM_HOME" uvm && export RTLV_UVM_HOME="$STAGE/uvm" ;;
    ibex) [ -d "$IBEX/dv/uvm/core_ibex" ] && copy "$IBEX" ibex ;;
    cva6) [ -d "$CVA6/verif/core-v-verif/lib" ] && copy "$CVA6" cva6 ;;
  esac || { echo "skipping $CLIP: no $1 (see the header of $0)" >&2; return 1; }
}
# The display socket stays reachable from the private runtime dir.
if [ -n "${WAYLAND_DISPLAY:-}" ] && [ "${WAYLAND_DISPLAY#/}" = "$WAYLAND_DISPLAY" ] \
  && [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]; then
  export WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"
fi

# --- script builder --------------------------------------------------------------------------
# `act STEP...` runs steps and captures a frame after each; `hold N` shows the last frame N
# frames long; `mark NAME` remembers the current frame (posters, galleries, hero).
CLIP="" FR="" N=0
S=() SEQ=()
declare -A MARK
begin() {
  CLIP="$1" FR="$WORK/frames/$1" N=0 S=("$PARK") SEQ=() MARK=()
  rm -rf "$FR"; mkdir -p "$FR"
  # the project directory is the (copied) design directory, shown relative: start it clean
  find "$STAGE" \( -name rtlv-layout.json -o -name 'rtlv-conventions.toml*' \) -delete
  # one private config/cache/runtime per clip: nothing carries over between clips. The config
  # dir is named relative to the stage (the app runs there), as dialogs show the user file.
  rm -rf "$STAGE/.config"; mkdir -p "$STAGE/.config"
  export XDG_CONFIG_HOME=.config XDG_CACHE_HOME="$WORK/xdg/$1/cache"
  export XDG_RUNTIME_DIR="$WORK/xdg/$1/run"
  mkdir -p "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
}
# The pointer rests on the empty title bar: the desktop's own cursor (or the last click) must
# not leave a hover tooltip in a frame (the status strip ones show local paths).
PARK="pointer=600,23"
shot() { N=$((N + 1)); local f; f="$FR/s$(printf %04d $N).png"; S+=("shot=$f"); SEQ+=("$f"); }
act() {
  local s
  for s in "$@"; do
    S+=("$s")
    case "$s" in mouse=* | hover=* | drag=* | move=*) S+=("$PARK") ;; esac
    shot
  done
}
quiet() { S+=("$@"); }   # steps without a frame
hold() { local i; for ((i = 1; i < $1; i++)); do SEQ+=("${SEQ[-1]}"); done; }
mark() { MARK[$1]=${#SEQ[@]}; }
# Ramp a wheel zoom: `zoom X Y DELTA COUNT`.
zoom() { local i; for ((i = 0; i < $4; i++)); do act "wheel=$1,$2,$3"; done; }
# Pan by dragging empty canvas in COUNT steps: `pan X Y DX DY COUNT`.
pan() {
  local i x="$1" y="$2"
  for ((i = 0; i < $5; i++)); do
    act "drag=$x,$y,$(echo "$x + $3" | bc),$(echo "$y + $4" | bc)"
  done
}
# Run the app on the script built so far (cwd: the stage, so sources are relative).
run() { launch "$APP" --size "$SIZE" --cache "$WORK/db/$CLIP" "$@"; }
# Same through a viewer script (scripts/view_*_uvm.sh), which picks its own cache.
launch() {
  local script; script="$(IFS=';'; echo "${S[*]}")"
  echo "== $CLIP: ${#S[@]} steps, ${#SEQ[@]} frames" >&2
  (cd "$STAGE" && "$@" --script "$script") >"$WORK/$CLIP.log" 2>&1 \
    || { echo "$CLIP: app failed, see $WORK/$CLIP.log" >&2; tail -5 "$WORK/$CLIP.log" >&2; exit 1; }
  if grep -q 'rtlv: script:' "$WORK/$CLIP.log"; then grep 'rtlv: script:' "$WORK/$CLIP.log" >&2; fi
  S=("$PARK")
}
# Encode the frames shown so far; the poster is the frame marked `poster` (else the middle).
encode() {
  local name="${1:-$CLIP}" seq="$WORK/seq/${1:-$CLIP}" i=0 f p
  rm -rf "$seq"; mkdir -p "$seq"
  for f in "${SEQ[@]}"; do i=$((i + 1)); ln -s "$f" "$seq/f$(printf %04d $i).png"; done
  "$FFMPEG" -hide_banner -loglevel error -y -framerate "$FPS" -i "$seq/f%04d.png" \
    -c:v libx264 -preset veryslow -tune animation -crf "${CRF:-28}" -pix_fmt yuv420p \
    -movflags +faststart -an "$OUT/$name.mp4"
  p=${MARK[poster]:-$(((${#SEQ[@]} + 1) / 2))}
  cp "${SEQ[$((p - 1))]}" "$OUT/$name.png"
  printf '%s: %d frames, %.1f s, %s bytes\n' "$name" "${#SEQ[@]}" \
    "$(echo "${#SEQ[@]} / $FPS" | bc -l)" "$(stat -c %s "$OUT/$name.mp4")" >&2
}
gallery() { # gallery TOPIC MARK...: the marked frames as gallery-TOPIC-1.png ...
  local topic="$1" i=0 m; shift
  for m in "$@"; do i=$((i + 1)); cp "${SEQ[$((MARK[$m] - 1))]}" "$OUT/gallery-$topic-$i.png"; done
}

# --- designs ---------------------------------------------------------------------------------
# shellcheck disable=SC2046
MINI=(--sv $(cd "$STAGE" && echo tests/fixtures/mini_riscv/*.sv) --top rv_top)
APB_TB=(--sv tests/fixtures/uvm_apb/apb_if.sv tests/fixtures/uvm_apb/apb_slave.sv
  tests/fixtures/uvm_apb/apb_pkg.sv tests/fixtures/uvm_apb/tb_top.sv --top tb_top --uvm uvm)
# An original dense-wiring demo: a controller drives twelve unrelated strobes into a datapath.
mkdir -p "$STAGE/demo"
cat >"$STAGE/demo/dense.sv" <<'SV'
// Dense wiring demo: a controller drives many unrelated strobes into a datapath.
module dn_ctrl (input logic clk, input logic rst_n,
  output logic start, stop, flush, halt, resume, wr_en, rd_en, clr_err, load_cfg, sync, step, arm);
  logic [11:0] s;
  always_ff @(posedge clk or negedge rst_n) if (!rst_n) s <= '0; else s <= {s[10:0], ~s[11]};
  assign {start, stop, flush, halt, resume, wr_en, rd_en, clr_err, load_cfg, sync, step, arm} = s;
endmodule
module dn_path (input logic clk, input logic rst_n,
  input logic start, stop, flush, halt, resume, wr_en, rd_en, clr_err, load_cfg, sync, step, arm,
  output logic [7:0] q);
  always_ff @(posedge clk or negedge rst_n)
    if (!rst_n) q <= '0;
    else q <= q + {start ^ stop, flush ^ halt, resume ^ wr_en, rd_en ^ clr_err, load_cfg, sync, step, arm};
endmodule
module dn_top (input logic clk, input logic rst_n, output logic [7:0] q);
  logic start, stop, flush, halt, resume, wr_en, rd_en, clr_err, load_cfg, sync, step, arm;
  dn_ctrl u_ctrl (.*);
  dn_path u_path (.*);
endmodule
SV

# --- clips -----------------------------------------------------------------------------------
clip_navigate() {
  begin navigate
  act settle; hold 12
  zoom 378 397 1 20; hold 8
  zoom 851 443 1 6; mark poster; hold 8
  act "mouse=154,23"; hold 8
  act "dive=u_xbar"; hold 10
  act "key=Backspace" "key=Escape" "key=F"; hold 8
  run "${MINI[@]}" --no-watch
  encode
}

clip_search() {
  begin search
  act settle; hold 8
  local q="" c
  for c in d m e m; do q+=$c; act "search=$q"; done
  mark poster; hold 8
  for c in _ a; do q+=$c; act "search=$q"; done
  hold 6
  act "key=Enter"; hold 14
  act "key=Escape"; hold 4
  q=""
  for c in r e g f; do q+=$c; act "search=$q"; done
  hold 6
  act "key=Enter"; hold 14
  act "up" "key=Escape" "key=F"; hold 6
  run "${MINI[@]}" --no-watch
  encode
}

clip_trace() {
  begin trace
  act settle; hold 8
  act "net=dmem_addr"; mark poster; hold 16
  act "rows=on"; hold 12
  act "row=0" "key=F"; hold 16
  act "row=1"; hold 16
  act "downstream=on"; hold 14
  act "key=Escape" "key=Escape" "up" "key=F"; hold 6
  run "${MINI[@]}" --no-watch
  encode
}

clip_bundles() {
  begin bundles
  act settle; hold 8
  act "expand"; hold 12
  act "collapse"; hold 6
  act "dive=u_core" "key=F"; hold 8
  act "preview=0"; hold 12
  act "accept=0,workspace"; hold 12
  act "ctrlclick=imem_addr" "ctrlclick=imem_rdata"; hold 6
  act "bundle"; mark poster; hold 16
  act "save=workspace"; hold 12
  act "key=Escape" "up" "key=F"; hold 6
  run "${MINI[@]}" --no-watch
  encode
}

clip_dense() {
  begin dense
  act settle; hold 10
  act "merged=0"; hold 12
  act "mouse=868,470"; mark poster; hold 12
  act "member=5"; hold 10
  act "member=9"; hold 10
  act "mouse=868,470"; hold 8
  act "key=Escape"; hold 8
  run --sv demo/dense.sv --top dn_top --no-watch
  encode
}

clip_issues() {
  begin issues
  act settle; hold 8
  act "issues=module"; hold 12
  act "issues=design"; mark poster; hold 14
  act "issue=alu_lt"; hold 16
  act "issue=csr_mepc"; hold 16
  act "key=Escape" "key=Escape" "up" "issues=off" "key=F"; hold 6
  run "${MINI[@]}" --no-watch
  encode
}

clip_live_edit() {
  begin live-edit
  local d="$STAGE/live/mini_riscv" add
  rm -rf "$STAGE/live"; mkdir -p "$STAGE/live"; cp -r "$STAGE/tests/fixtures/mini_riscv" "$d"
  cp "$d/rv_top.sv" "$WORK/rv_top.orig.sv"
  # the edit: a second timer (a watchdog) on the GPIO select lines; first saved half-written
  add='  logic wdt_irq;\n  rv_apb_timer u_wdt (\n    .pclk(clk), .presetn(rst_n),\n    .s_psel(t1_psel), .s_penable(t1_penable), .s_pwrite(t1_pwrite),\n    .s_paddr(t1_paddr), .s_pwdata(t1_pwdata), .s_pready(), .s_prdata(),\n    .irq(wdt_irq));\n\n'
  sed "s/^  assign dmem_ready = /${add}  assign dmem_ready = /" "$WORK/rv_top.orig.sv" >"$WORK/rv_top.edit.sv"
  sed "s/^  assign dmem_ready = /  rv_apb_timer u_wdt (\n    .pclk(clk),\n  assign dmem_ready = /" \
    "$WORK/rv_top.orig.sv" >"$WORK/rv_top.half.sv"
  act settle; hold 10
  act "put=$WORK/rv_top.half.sv,live/mini_riscv/rv_top.sv"; hold 16
  act "put=$WORK/rv_top.edit.sv,live/mini_riscv/rv_top.sv"; mark poster; hold 20
  act "key=F"; hold 10
  act "put=$WORK/rv_top.orig.sv,live/mini_riscv/rv_top.sv"; hold 12
  act "key=F"; hold 6
  # shellcheck disable=SC2046
  run --sv $(cd "$STAGE" && echo live/mini_riscv/*.sv) --top rv_top
  encode
}

clip_arrange() {
  begin arrange
  act settle; hold 8
  local i
  for i in 1 2 3 4 5 6 7 8; do act "move=u_timer,0,-10"; done; hold 4
  for i in 1 2 3 4 5 6 7 8; do act "move=u_bridge,0,12"; done; hold 6
  act "move=u_gpio,40,40"; hold 6
  act "undo"; hold 8
  run "${MINI[@]}" --no-watch
  # a new session: the moved blocks are where they were left
  act settle; mark poster; hold 14
  act "reset"; hold 14
  run "${MINI[@]}" --no-watch
  encode
}

clip_conventions() {
  begin conventions
  act settle; quiet "embed=on"
  act "editor"; hold 10
  act "convtab=presets"; hold 6
  act "convselect=preset:APB"; mark poster; hold 14
  act "convcopy=preset:APB:workspace"; hold 6
  act "convtab=workspace"; hold 6
  act "convselect=workspace:APB"; hold 16
  act "editor"; hold 6
  run "${MINI[@]}" --no-watch
  encode
}

clip_themes() {
  begin themes
  act "theme=dark"; hold 14
  act "theme=light"; mark poster; hold 14
  act "net=dmem_addr"; hold 14
  act "theme=dark"; hold 14
  act "key=Escape"; hold 6
  run "${MINI[@]}" --no-watch
  encode
}

clip_uvm_tree() {
  begin uvm-tree
  need uvm || return 0
  act settle; hold 8
  act "testbench"; hold 12
  act "component=uvm_test_top.env"; hold 10
  act "component=uvm_test_top.env.master"; mark poster; hold 12
  act "component=uvm_test_top.env.master.drv"; hold 12
  act "test=override_test"; hold 14
  act "component=uvm_test_top.env.sb"; hold 12
  act "rtl"; hold 6
  run "${APB_TB[@]}" --no-watch
  encode
}

clip_uvm_overlay() {
  begin uvm-overlay
  need uvm || return 0
  act settle; hold 4
  act "testbench"; hold 8
  act "component=uvm_test_top.env"; mark poster; hold 16
  act "component=uvm_test_top.env.cov"; hold 12
  act "component=uvm_test_top.env.slave_1.mon"; hold 14
  act "component=uvm_test_top.env.sb"; hold 14
  act "rtl"; hold 4
  run "${APB_TB[@]}" --no-watch --uvm-test base_test --uvm-topology tests/fixtures/uvm_apb/topology_mismatch.json
  encode
}

clip_gallery_getting_started() {
  begin gallery-getting-started
  act settle; mark g1
  act "click=u_core"; mark g2
  act "dive=u_core"; mark g3
  act "net=dmem_addr"; mark g4
  run "${MINI[@]}" --no-watch
  gallery getting-started g1 g2 g3 g4
}

# Real-world testbenches through their viewer scripts. Their database caches and patched
# copies go under the stage too (relative paths in every panel).
ibex() {
  RTLV_IBEX_REPO="$STAGE/ibex" RTLV_UVM_HOME="$STAGE/uvm" XDG_CACHE_HOME="$STAGE/.cache" \
    launch "$ROOT/scripts/view_ibex_uvm.sh" --size "$SIZE" "$@"
}
cva6() {
  RTLV_CVA6_REPO="$STAGE/cva6" RTLV_UVM_HOME="$STAGE/uvm" XDG_CACHE_HOME="$STAGE/.cache" \
    launch "$ROOT/scripts/view_cva6_uvm.sh" --size "$SIZE" "$@"
}

clip_uvm_ibex() {
  begin uvm-ibex
  need uvm && need ibex || return 0
  act settle; hold 6
  act "testbench"; hold 12
  act "component=uvm_test_top.env"; hold 14
  act "component=uvm_test_top.env.data_if_response_agent"; hold 12
  act "component=uvm_test_top.env.irq_agent"; hold 12
  act "component=uvm_test_top.env.cosim_agent"; mark poster; hold 12
  act "rtl" "key=F"; hold 6
  ibex --uvm-test core_ibex_base_test
  encode
}

clip_iface_members() {
  begin iface-members
  need uvm && need ibex || return 0
  act settle; hold 10
  zoom 680 380 1 8; hold 6
  act "click=dut.fetch_enable_i"; hold 14
  act "mouse=868,470"; mark poster; hold 14
  act "member=2"; hold 12
  act "rows=on"; hold 12
  act "mouse=868,470" "key=Escape" "key=F"; hold 6
  ibex --uvm-test core_ibex_base_test
  encode
}

clip_groups() {
  begin groups
  need uvm && need cva6 || return 0
  act settle; mark g1; hold 12
  act "group=rvfi_csr_*if[*]"; mark g2; mark poster; hold 16
  act "key=F"; hold 10
  act "group=rvfi_csr_*if[*]"; hold 10
  act "groupsel=obi_fetch_if,obi_store_if,obi_load_if,obi_amo_if"; mark g3; hold 16
  act "ungroup=group"; hold 10
  act "key=Escape" "key=F"; hold 6
  cva6
  encode
}

clip_gallery_uvm() {
  begin gallery-uvm
  need uvm || return 0
  act settle; mark g1
  act "testbench"; mark g2
  act "component=uvm_test_top.env.master.drv"; mark g3
  act "test=override_test"; mark g4
  run "${APB_TB[@]}" --no-watch
  gallery uvm g1 g2 g3 g4
}

clip_gallery_groups() {
  begin gallery-groups
  need uvm && need cva6 || return 0
  act settle; mark g1
  act "group=rvfi_csr_*if[*]"; mark g2
  act "group=rvfi_csr_*if[*]" "groupsel=obi_fetch_if,obi_store_if,obi_load_if,obi_amo_if"; mark g3
  cva6
  gallery groups g1 g2 g3
}

# A montage of navigate, trace and uvm-tree frames (recorded first if needed).
clip_hero() {
  local part c from n i
  for c in navigate trace uvm-tree; do [ -d "$WORK/seq/$c" ] || "clip_${c//-/_}"; done
  begin hero
  for part in "navigate 9 38" "trace 8 30" "uvm-tree 10 32"; do
    read -r c from n <<<"$part"
    [ -d "$WORK/seq/$c" ] || continue
    for ((i = from; i < from + n; i++)); do SEQ+=("$(readlink -f "$WORK/seq/$c/f$(printf %04d $i).png")"); done
  done
  MARK[poster]=$((38 + 22))
  encode
}

# --- MANIFEST.md -----------------------------------------------------------------------------
declare -A DESIGN=(
  [hero]="mini_riscv, uvm_apb" [navigate]=mini_riscv [search]=mini_riscv [trace]=mini_riscv
  [bundles]=mini_riscv [dense]="demo/dense.sv (generated)" [issues]=mini_riscv
  [live-edit]="mini_riscv (temp copy)" [arrange]=mini_riscv [conventions]=mini_riscv
  [themes]=mini_riscv [uvm-tree]=uvm_apb [uvm-overlay]="uvm_apb + topology_mismatch.json"
  [uvm-ibex]="ibex (Apache-2.0)" [iface-members]="ibex (Apache-2.0)" [groups]="CVA6 (Solderpad)"
  [gallery-getting-started]=mini_riscv [gallery-uvm]=uvm_apb [gallery-groups]="CVA6 (Solderpad)")
declare -A SHOWS=(
  [hero]="montage: zoom and dive, signal trace, UVM testbench"
  [navigate]="semantic zoom into u_core (auto dive), breadcrumb back, double-click dive, Backspace, fit"
  [search]="Ctrl+K palette: type, pick a net (trace opens), pick an instance (jump)"
  [trace]="signal panel Code tab, Drivers and loads, row click across hierarchy, downstream option"
  [bundles]="auto APB bundles, expand/collapse all, suggestion preview/accept, Create bundle from selection"
  [dense]="12-signal merged wire, Expand merged wires, picking members"
  [issues]="Issues tab (module, whole design), go to an issue: markers highlighted"
  [live-edit]="saves to a temp copy: half-written edit (partial), new instance marked NEW, revert"
  [arrange]="drag blocks, undo, restart keeps the layout, Reset layout"
  [conventions]="Conventions window: presets, copy APB to workspace, rule details"
  [themes]="dark and light theme with a highlighted trace"
  [uvm-tree]="Testbench tree, components, ports/connections, test picker (override_test)"
  [uvm-overlay]="simulator topology dump: confirmed / sim-only components, differences strip"
  [uvm-ibex]="ibex UVM env: agents, scoreboard, vif bindings"
  [iface-members]="ibex tb top: dut pins wired to dut_if members, merged wire expanded and traced"
  [groups]="CVA6 tb: collapsed instance group x140, expand, collapse, user group, ungroup"
  [gallery-getting-started]="1 first view, 2 select, 3 dive, 4 signal trace"
  [gallery-uvm]="1 RTL top, 2 Testbench view, 3 driver component, 4 override_test"
  [gallery-groups]="1 collapsed group, 2 expanded, 3 user group")
manifest() {
  local m="$OUT/MANIFEST.md" c f d
  {
    echo "# site/media manifest"
    echo
    echo "Generated by \`scripts/record_demo.sh\` (1280x800 window, $FPS fps, H.264 yuv420p crf ${CRF:-28}, no audio)."
    echo "Every clip has a poster \`<name>.png\`. Designs: repo fixtures (original), ibex (Apache-2.0), CVA6 (Solderpad)."
    echo
    echo "| file | design | shows | duration | size |"
    echo "|---|---|---|---|---|"
    for c in "${ALL[@]}"; do
      if [ -f "$OUT/$c.mp4" ]; then
        d="$({ "$FFMPEG" -hide_banner -i "$OUT/$c.mp4" 2>&1 || true; } \
          | sed -n 's/.*Duration: 00:00:\([0-9.]*\).*/\1 s/p')"
        echo "| $c.mp4 (+ .png) | ${DESIGN[$c]} | ${SHOWS[$c]} | $d | $(du -k "$OUT/$c.mp4" | cut -f1) KB |"
      fi
      for f in "$OUT/${c}"-[0-9].png; do
        [ -f "$f" ] && echo "| $(basename "$f") | ${DESIGN[$c]} | ${SHOWS[$c]} | - | $(du -k "$f" | cut -f1) KB |"
      done
    done
    echo
    echo "Total: $(du -ck "$OUT"/*.mp4 "$OUT"/*.png | tail -1 | cut -f1) KB"
  } >"$m"
}

for c in "${CLIPS[@]+"${CLIPS[@]}"}"; do
  fn="clip_${c//-/_}"
  declare -F "$fn" >/dev/null || { echo "unknown clip $c (see --list)" >&2; exit 2; }
  "$fn"
done
manifest
# Privacy check (needs tesseract): no recorded frame may show a local absolute path.
if command -v tesseract >/dev/null && [ -d "$WORK/frames" ]; then
  find "$WORK/frames" "$OUT" -name '*.png' -print0 \
    | OMP_THREAD_LIMIT=1 xargs -0 -P "$(nproc)" -I{} sh -c \
      'tesseract "$1" - 2>/dev/null | sed "s|^|$(basename "$(dirname "$1")")/$(basename "$1")\t|"' _ {} \
    >"$WORK/ocr.txt"
  if awk -F'\t' -v home="$(basename "$HOME")/" \
    '$2 ~ /\/home\/|\/tmp\/|\/mnt\/|\/Users\/|[A-Z]:\\|rtlv-demo\./ || index($2, home) { print; bad = 1 } END { exit !bad }' \
    "$WORK/ocr.txt" >&2; then
    echo "privacy check FAILED: the frames above show local paths" >&2; exit 1
  fi
  echo "privacy check: no local paths in $(grep -c . "$WORK/ocr.txt") OCR lines" >&2
fi
echo "media in $OUT" >&2
