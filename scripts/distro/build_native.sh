#!/usr/bin/env bash
# Native build + full gate inside a RHEL 8 class build container (rtlv-build:*).
# Mounts expected (see run_native.sh):
#   /src        rtlv tree (read only; snapshot of HEAD or of the working tree)
#   /slang-src  slang sources (read only; a git clone of the slang checkout)
#   /uvm        UVM 1.2 (read only, optional)
#   /work       writable scratch (slang builds, rtlv copies, cargo targets)
# Env: JOBS (default 4: slang TUs need ~1 GB each), SKIP_CHECK=1 to only build,
#   SRC (name of the snapshot, picks /work/rtlv-$SRC), SLANG_LIBDIR=default|lib,
#   SLANG_MIMALLOC=OFF|ON. Prints SLANG_BUILD=<dir> for build_bundle.sh.
set -euo pipefail
JOBS="${JOBS:-4}"
SLANG_LIBDIR="${SLANG_LIBDIR:-default}"
SLANG_MIMALLOC="${SLANG_MIMALLOC:-OFF}"
log() { echo "== $(date +%T) $*"; }
log "toolchain: $(g++ --version | head -1); $(cmake --version | head -1); $(cargo --version); $(python3 --version 2>&1); /usr/bin/time: $([ -x /usr/bin/time ] && echo yes || echo no)"

# 1. slang (Release, static, tools on, tests off).
#    SLANG_LIBDIR=default keeps slang's GNUInstallDirs layout (lib64 on RHEL/Fedora/SUSE);
#    =lib forces lib/ (needed by build_helper.sh before T53a).
#    SLANG_MIMALLOC=OFF: slang's mimalloc malloc override crashes on glibc 2.44 (T52).
SB="/work/slang-build-$SLANG_LIBDIR-mimalloc-$SLANG_MIMALLOC"
if [ ! -x "$SB/bin/slang" ]; then
  [ -d /work/slang ] || cp -a /slang-src /work/slang
  libdir=(); [ "$SLANG_LIBDIR" = lib ] && libdir=(-DCMAKE_INSTALL_LIBDIR=lib)
  log "configure slang into $SB"
  cmake -S /work/slang -B "$SB" -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DSLANG_INCLUDE_TESTS=OFF -DSLANG_INCLUDE_TOOLS=ON -DBUILD_SHARED_LIBS=OFF \
    -DSLANG_USE_MIMALLOC="$SLANG_MIMALLOC" "${libdir[@]}" \
    -DCMAKE_EXE_LINKER_FLAGS="-static-libstdc++ -static-libgcc"
  log "build slang"
  cmake --build "$SB" --parallel "$JOBS"
fi
"$SB/bin/slang" --version
log "slang libraries: $(cd "$SB" && ls -d lib*/libsvlang.a)"
echo "SLANG_BUILD=$SB"

# 2. rtlv tree copy (the gate writes target/ inside the tree). One copy per snapshot kind;
#    files removed from the snapshot are removed here too (cargo target/ is kept).
R="/work/rtlv-${SRC:-head}"
log "sync rtlv sources into $R"
mkdir -p "$R"
find "$R" -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} +
tar -C /src --exclude=./target -cf - . | tar -C "$R" -xf -
cd "$R"
export RTLV_SLANG="$SB/bin/slang" RTLV_SLANG_BUILD="$SB"
[ -d /uvm/src ] && export RTLV_UVM_HOME=/uvm
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$JOBS}"
if [ "${SKIP_CHECK:-0}" != 1 ]; then
  log "scripts/check.sh --helper (RTLV_UVM_HOME=${RTLV_UVM_HOME:-unset})"
  scripts/check.sh --helper
  log "check.sh --helper PASSED"
fi
