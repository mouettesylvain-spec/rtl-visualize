#!/usr/bin/env bash
# Bundle smoke test, run INSIDE a distro container (see run_matrix.sh), as root.
# Mounts: /bundle (extracted bundle dir, ro), /fixtures (tests/fixtures, ro), /uvm (UVM 1.2, ro,
# optional), /out (results, rw). Args: <label>. Env: GUI=0 skips the GUI part.
# Steps: CLI on a bare image (no packages added) -> rtlv help, build mini_riscv, inspect,
# UVM build + uvm-tree vs tests/fixtures/uvm_apb/expected.md; then the distro's GUI runtime
# packages (pkgs_for) + Xvfb, rtlv-app --script "fit;shot=..." with Mesa llvmpipe (GL/EGL)
# and lavapipe (Vulkan). Results: /out/<label>.log, /out/<label>-{gl,vk}.png, /out/<label>.result
set -uo pipefail
L="${1:?label}"
OUT=/out; B=/bundle/bin; F=/fixtures
export PATH="$B:$PATH" RTLV_SLANG="$B/slang" HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/xdg XDG_CONFIG_HOME=/tmp/cfg
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME"; chmod 700 "$XDG_RUNTIME_DIR"
res=()
ok() { res+=("$1=PASS"); echo "## PASS $1"; }
ko() { res+=("$1=FAIL"); echo "## FAIL $1"; }
step() { local n="$1"; shift; echo "## step $n: $*"; if "$@"; then ok "$n"; else ko "$n"; fi; }
. /etc/os-release
echo "## os: $PRETTY_NAME; $(getconf GNU_LIBC_VERSION); kernel $(uname -r)"

step help rtlv help
step slang-version slang --version
step helper-version rtlv-slang --version
step build-mini sh -c "rtlv build $F/mini_riscv/*.sv --top rv_top --cache /tmp/c-mini"
step build-no-env sh -c "env -u RTLV_SLANG rtlv build $F/mini_riscv/*.sv --top rv_top --cache /tmp/c-mini2 >/dev/null"  # slang found via PATH?
step inspect sh -c "rtlv inspect /tmp/c-mini | head -20"
if [ -d /uvm/src ]; then
  export RTLV_UVM_HOME=/uvm
  u=$F/uvm_apb
  step build-uvm rtlv build "$u/apb_if.sv" "$u/apb_slave.sv" "$u/apb_pkg.sv" "$u/tb_top.sv" --top tb_top --cache /tmp/c-uvm
  # first fenced block after "## base_test" (pure bash: no awk in opensuse/tumbleweed)
  f=0; n=0; while IFS= read -r line; do
    if [ $f = 0 ]; then [ "$line" = "## base_test" ] && f=1; continue; fi
    case "$line" in '```'*) n=$((n + 1)); [ $n = 2 ] && break; continue ;; esac
    [ $n = 1 ] && printf '%s\n' "$line"
  done < "$u/expected.md" > /tmp/uvm-expected.txt
  same() { [ "$(cat "$1")" = "$(cat "$2")" ] || { echo "-- expected:"; cat "$1"; echo "-- got:"; cat "$2"; false; }; }
  step uvm-tree sh -c "rtlv uvm-tree /tmp/c-uvm --test base_test > /tmp/uvm-got.txt"
  step uvm-tree-expected same /tmp/uvm-expected.txt /tmp/uvm-got.txt  # no diff(1) in minimal images
fi

pkgs_for() {  # GUI runtime: X11 client libs, xkbcommon-x11, EGL+llvmpipe, Vulkan loader+lavapipe, Xvfb
  case "$ID" in
    almalinux|rocky|rhel|centos)
      if [ "${VERSION_ID%%.*}" -ge 10 ]; then  # EL10: no Xvfb; headless weston (EPEL) + Wayland
        echo "weston libwayland-client libwayland-egl libwayland-cursor libxkbcommon mesa-libEGL mesa-dri-drivers vulkan-loader mesa-vulkan-drivers"
        return
      fi
      echo "xorg-x11-server-Xvfb libX11 libXcursor libXrandr libXi libxkbcommon-x11 mesa-libEGL mesa-dri-drivers vulkan-loader mesa-vulkan-drivers" ;;
    fedora)
      echo "xorg-x11-server-Xvfb libX11 libXcursor libXrandr libXi libxkbcommon-x11 mesa-libEGL mesa-dri-drivers vulkan-loader mesa-vulkan-drivers" ;;
    debian|ubuntu)
      echo "xvfb libx11-6 libx11-xcb1 libxcursor1 libxrandr2 libxi6 libxkbcommon-x11-0 libegl1 libgl1-mesa-dri libvulkan1 mesa-vulkan-drivers" ;;
    opensuse-leap|opensuse-tumbleweed)
      echo "xvfb-run xorg-x11-server-Xvfb libX11-6 libX11-xcb1 libXcursor1 libXrandr2 libXi6 libxkbcommon-x11-0 Mesa-libEGL1 Mesa-dri libvulkan1 libvulkan_lvp" ;;
    arch)
      echo "xorg-server-xvfb libx11 libxcursor libxrandr libxi libxkbcommon-x11 mesa vulkan-icd-loader vulkan-swrast" ;;
  esac
}
install() {
  local p; p="$(pkgs_for)"; echo "## packages: $p"
  case "$ID" in
    almalinux|rocky|rhel|centos|fedora)  # strict=0: install what the repos have (UBI lacks some)
      if [ "${VERSION_ID%%.*}" -ge 10 ] && [ "$ID" != fedora ]; then  # weston: EPEL, deps in CRB
        dnf -y -q install epel-release dnf-plugins-core && dnf config-manager --set-enabled crb
      fi
      dnf -y -q --setopt=strict=0 install $p
      local miss=""; for x in $p; do rpm -q "$x" >/dev/null 2>&1 || miss+=" $x"; done
      [ -z "$miss" ] || { echo "## missing packages:$miss"; return 1; } ;;
    debian|ubuntu)
      if [ "$ID" = debian ] && [ "$VERSION_ID" = 11 ]; then  # EOL: deb.debian.org pool purged (404)
        printf 'deb http://archive.debian.org/debian bullseye main\ndeb http://archive.debian.org/debian-security bullseye-security main\n' > /etc/apt/sources.list
        rm -f /etc/apt/sources.list.d/*
      fi
      apt-get -qq update && DEBIAN_FRONTEND=noninteractive apt-get -qq -y install --no-install-recommends $p >/dev/null ;;
    opensuse-*) zypper -q -n install --no-recommends $p ;;
    arch) pacman -Sy --noconfirm --needed -q $p >/dev/null ;;
  esac
}
shot() {  # $1 = gl|vk
  local tag="$1" png="$OUT/$L-$1.png"; rm -f "$png"
  local envs=(LIBGL_ALWAYS_SOFTWARE=1)
  if [ "$tag" = gl ]; then envs+=(WGPU_BACKEND=gl VK_ICD_FILENAMES=/nonexistent.json); else envs+=(WGPU_BACKEND=vulkan); fi
  env "${envs[@]}" timeout 180 rtlv-app --sv "$F"/mini_riscv/*.sv --top rv_top --cache /tmp/c-gui-$tag \
    --no-watch --size 1280x800 --script "fit;shot=$png" > "/tmp/app-$tag.log" 2>&1
  local rc=$?; sed 's/^/   app: /' "/tmp/app-$tag.log" | tail -15
  # A non-empty picture is not enough (a "Build failed" page is one): the build must have
  # written a design index into the cache too.
  [ "$rc" = 0 ] && [ -s "$png" ] && { compgen -G "/tmp/c-gui-$tag/index.json" || compgen -G "/tmp/c-gui-$tag/*/index.json"; } >/dev/null  # no find(1) in rockylinux:8
}
if [ "${GUI:-1}" = 1 ]; then
  if install; then ok gui-packages; else ko gui-packages; fi
  if command -v Xvfb >/dev/null; then
    Xvfb :99 -screen 0 1600x1000x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
    export DISPLAY=:99; sleep 2
    step gui-gl shot gl
    step gui-vk shot vk
    kill %1 2>/dev/null
  elif command -v weston >/dev/null; then  # headless Wayland compositor (EL10)
    weston --backend=headless --socket=wayland-9 --width=1600 --height=1000 >/tmp/weston.log 2>&1 &
    export WAYLAND_DISPLAY=wayland-9; unset DISPLAY; sleep 3
    step gui-gl-wayland shot gl
    step gui-vk-wayland shot vk
    kill %1 2>/dev/null
  else ko no-headless-display; fi
fi
printf '%s\n' "${res[@]}" > "$OUT/$L.result"
echo "## result $L: ${res[*]}"
[ -n "${HOSTID:-}" ] && chown "$HOSTID" "$OUT/$L"* 2>/dev/null
true
