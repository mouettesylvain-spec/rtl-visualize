#!/usr/bin/env bash
# Portable Linux x86_64 bundle built on the RHEL 8 base (glibc 2.28 floor).
#   scripts/distro/build_bundle.sh [alma8|rocky8]   -> target/dist/rtlv-<version>-linux-x86_64.tar.gz
# Contents: bin/{rtlv,rtlv-app,rtlv-slang,slang} (C++ parts with static libstdc++/libgcc),
# BUILDINFO.txt (toolchain, max GLIBC_/GLIBCXX_ symbol versions, ldd), README.txt.
# Host part: prepares sources/slang via run_native.sh (SKIP_CHECK=1), then reruns itself
# inside the build container with --inside.
set -euo pipefail
# Env: SRC=head|worktree, SLANG_MIMALLOC (default OFF), SLANG_LIBDIR (default lib, which also
# works with a helper build that predates lib64 support), JOBS, RTLV_VERSION.
# slang for the bundle is built without mimalloc: its malloc override makes slang and
# rtlv-slang crash at start-up on glibc 2.44 (Fedora 45, Arch; docs/distro-compat.md).
if [ "${1:-}" != --inside ]; then
  ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
  TAG="${1:-alma8}"
  export SRC="${SRC:-head}" SLANG_MIMALLOC="${SLANG_MIMALLOC:-OFF}" SLANG_LIBDIR="${SLANG_LIBDIR:-lib}"
  SKIP_CHECK=1 "$ROOT/scripts/distro/run_native.sh" "$TAG"
  IMG="rtlv-build:$TAG"; [ "${PLAIN:-1}" = 1 ] || IMG="$IMG-wa"
  mkdir -p "$ROOT/target/dist"
  exec docker run --rm --name "rtlv-bundle-$TAG" -u "$(id -u):$(id -g)" -e HOME=/work -e CARGO_HOME=/work/.cargo-home \
    -e JOBS="${JOBS:-4}" -e RTLV_VERSION="${RTLV_VERSION:-}" -e BASE_TAG="$TAG" -e SRC \
    -e SLANG_MIMALLOC -e SLANG_LIBDIR \
    -v "$ROOT/target/distro-tmp/$TAG:/work" -v "$ROOT/target/dist:/out" \
    -v "$ROOT/scripts/distro:/distro:ro" "$IMG" /distro/build_bundle.sh --inside
fi

JOBS="${JOBS:-4}"
SB="/work/slang-build-$SLANG_LIBDIR-mimalloc-$SLANG_MIMALLOC"  # built by build_native.sh
cd "/work/rtlv-$SRC"
VERSION="${RTLV_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' crates/rtlv-cli/Cargo.toml | head -1)}"
NAME="rtlv-$VERSION-linux-x86_64"
STAGE=/work/stage/$NAME
rm -rf /work/stage && mkdir -p "$STAGE/bin"

echo "== cargo build --release (rtlv, rtlv-app)"
CARGO_BUILD_JOBS="$JOBS" cargo build --release --locked -p rtlv-cli -p rtlv-app

echo "== rtlv-slang with static libstdc++/libgcc"
HB=/work/bundle-helper-${SB#/work/slang-build-}
gen=(); command -v ninja >/dev/null && [ ! -f "$HB/CMakeCache.txt" ] && gen=(-G Ninja)
cmake -S helper/rtlv-slang -B "$HB" "${gen[@]}" -DRTLV_SLANG_BUILD="$SB" \
  -DCMAKE_EXE_LINKER_FLAGS="-static-libstdc++ -static-libgcc"
cmake --build "$HB" --parallel "$JOBS"

cp target/release/rtlv target/release/rtlv-app "$HB/rtlv-slang" "$SB/bin/slang" "$STAGE/bin/"
strip "$STAGE"/bin/*

{
  echo "rtlv $VERSION linux-x86_64 bundle, built $(date -u +%F) on $(cat /etc/redhat-release) (${BASE_TAG:-?})"
  echo "toolchain: $(rustc --version); $(g++ --version | head -1); glibc $(ldd --version | head -1 | awk '{print $NF}')"
  echo "slang: $("$STAGE/bin/slang" --version | head -1) (mimalloc: $SLANG_MIMALLOC); helper: $("$STAGE/bin/rtlv-slang" --version | tr '\n' ' ')"
  for f in "$STAGE"/bin/*; do
    b=$(basename "$f")
    g=$(objdump -T "$f" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1 || true)
    x=$(objdump -T "$f" | grep -o 'GLIBCXX_[0-9.]*' | sort -uV | tail -1 || true)
    echo "$b: max ${g:-none} ${x:-no-GLIBCXX}; NEEDED: $(objdump -p "$f" | awk '/NEEDED/{printf "%s ", $2}')"
  done
  echo; echo "ldd:"; for f in "$STAGE"/bin/*; do echo "[$(basename "$f")]"; ldd "$f"; done
} > "$STAGE/BUILDINFO.txt"
cat > "$STAGE/README.txt" <<'TXT'
rtlv portable bundle (Linux x86_64, glibc >= 2.28: RHEL/Alma/Rocky 8+, Debian 10+, Ubuntu 20.04+, ...).
  export PATH="$PWD/bin:$PATH"            # rtlv, rtlv-app, rtlv-slang (helper), slang
  export RTLV_SLANG="$PWD/bin/slang"      # stock slang (also the fallback of rtlv-slang)
  rtlv-app --sv design/*.sv --top my_top
rtlv-slang next to the executables is picked up automatically. UVM: export RTLV_UVM_HOME=/path/to/uvm-1.2.
GUI runtime libraries (X11/Wayland, EGL or Vulkan) per distribution: see docs/distro-compat.md.
TXT
cat "$STAGE/BUILDINFO.txt"
tar -C /work/stage -czf "/out/$NAME.tar.gz" "$NAME"
echo "built /out/$NAME.tar.gz ($(du -h "/out/$NAME.tar.gz" | cut -f1))"
