#!/usr/bin/env bash
# Host wrapper: RHEL 8 class native build + scripts/check.sh --helper in a container.
#   scripts/distro/run_native.sh [alma8|rocky8|ubi8]
# Env:
#   SRC=head (default) | worktree   rtlv tree: `git archive HEAD`, or the working tree including
#                                   uncommitted and untracked (not ignored) files
#   PLAIN=1 (default) | 0           1: stock RHEL 8 (python3 3.6, no `time`); 0: T52 workarounds
#   SLANG_LIBDIR=default | lib      default: slang's own layout (lib64 on RHEL); lib: force lib/
#   SLANG_MIMALLOC=OFF (default) | ON
#   SKIP_CHECK=1                    build only;  JOBS (default 4)
# slang comes from a local git clone of RTLV_SLANG_SRC (default /mnt/d/visualizer/slang; never
# modified). The Rust toolchain is the channel of the tree's rust-toolchain.toml.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TAG="${1:-alma8}"
case "$TAG" in
  alma8) BASE=almalinux:8 ;; rocky8) BASE=rockylinux:8 ;; ubi8) BASE=registry.access.redhat.com/ubi8/ubi ;;
  *) echo "unknown base $TAG" >&2; exit 2 ;;
esac
SRC="${SRC:-head}"; PLAIN="${PLAIN:-1}"
SLANG_SRC="${RTLV_SLANG_SRC:-/mnt/d/visualizer/slang}"
UVM="${RTLV_UVM_HOME:-/home/pc/uvm-1.2}"
TMP="$ROOT/target/distro-tmp"
SNAP="$TMP/src-$SRC"
mkdir -p "$TMP/$TAG"
case "$SRC" in
  head)
    if [ ! -d "$SNAP" ] || [ "${REFRESH:-0}" = 1 ]; then
      rm -rf "$SNAP" && mkdir -p "$SNAP" && git -C "$ROOT" archive HEAD | tar -x -C "$SNAP"
    fi ;;
  worktree)  # always fresh: tracked + untracked files, .gitignore respected (no target/)
    rm -rf "$SNAP" && mkdir -p "$SNAP"
    (cd "$ROOT" && git ls-files -co --exclude-standard -z | tar --null -T - -cf -) | tar -x -C "$SNAP" ;;
  *) echo "SRC must be head or worktree" >&2; exit 2 ;;
esac
if [ ! -d "$TMP/slang-src" ]; then
  # A clone (not an archive): slang derives its version (11.0.N+hash) from `git describe`.
  git clone -q "$SLANG_SRC" "$TMP/slang-src"
fi
RUST="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$SNAP/rust-toolchain.toml" 2>/dev/null || true)"
RUST="${RUST:-1.94.0}"  # trees before rust-toolchain.toml were formatted with 1.94.0
IMG="rtlv-build:$TAG"; [ "$PLAIN" = 1 ] || IMG="$IMG-wa"
if [ "$(docker image inspect -f '{{index .Config.Labels "rtlv.rust"}}' "$IMG" 2>/dev/null)" != "$RUST" ]; then
  docker build -f "$ROOT/scripts/distro/Dockerfile.rhel8-build" --build-arg BASE="$BASE" \
    --build-arg RUST_TOOLCHAIN="$RUST" --build-arg PLAIN="$PLAIN" -t "$IMG" "$ROOT/scripts/distro"
fi
uvm_mount=()
[ -d "$UVM/src" ] && uvm_mount=(-v "$UVM:/uvm:ro")
docker run --rm --name "rtlv-native-$TAG" -u "$(id -u):$(id -g)" -e HOME=/work -e CARGO_HOME=/work/.cargo-home \
  -e JOBS="${JOBS:-4}" -e SKIP_CHECK="${SKIP_CHECK:-0}" -e SRC="$SRC" \
  -e SLANG_LIBDIR="${SLANG_LIBDIR:-default}" -e SLANG_MIMALLOC="${SLANG_MIMALLOC:-OFF}" \
  -v "$SNAP:/src:ro" -v "$TMP/slang-src:/slang-src:ro" "${uvm_mount[@]}" \
  -v "$TMP/$TAG:/work" -v "$ROOT/scripts/distro:/distro:ro" \
  "$IMG" /distro/build_native.sh
