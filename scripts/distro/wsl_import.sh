#!/usr/bin/env bash
# Create the WSL distro `rtlv-rocky8` (Rocky Linux 8 + GUI runtime + the bundle in /opt/rtlv)
# from a docker container rootfs. Run from a WSL distro with docker and wsl.exe interop.
#   scripts/distro/wsl_import.sh            -> %LOCALAPPDATA%\rtlv-wsl\rtlv-rocky8
#   wsl.exe -d rtlv-rocky8 -- /opt/rtlv/bin/rtlv-app --sv /opt/rtlv/fixtures/mini_riscv/*.sv --top rv_top
# Remove: wsl.exe --unregister rtlv-rocky8   (deletes its virtual disk; then delete %LOCALAPPDATA%\rtlv-wsl)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
NAME="${WSL_NAME:-rtlv-rocky8}"
WSL=/mnt/c/WINDOWS/system32/wsl.exe
command -v wsl.exe >/dev/null && WSL=wsl.exe
LAD_WIN="$(/mnt/c/WINDOWS/system32/cmd.exe /c 'echo %LOCALAPPDATA%' 2>/dev/null | tr -d '\r')"
DIR_WIN="$LAD_WIN\\rtlv-wsl"; DIR="$(wslpath -u "$DIR_WIN")"
TGZ="$(ls -t "$ROOT"/target/dist/rtlv-*-linux-x86_64.tar.gz | head -1)"
FIX="$ROOT/target/distro-tmp/src/tests/fixtures"; [ -d "$FIX" ] || FIX="$ROOT/tests/fixtures"
if "$WSL" --list --quiet 2>/dev/null | iconv -f utf-16le -t utf-8 | tr -d '\r' | grep -qx "$NAME"; then
  echo "$NAME is already registered (remove: wsl.exe --unregister $NAME)" >&2; exit 1
fi
mkdir -p "$DIR" "$ROOT/target/distro-tmp/wsl"
C="rtlv-wsl-rootfs"
docker rm -f "$C" >/dev/null 2>&1 || true
docker run --name "$C" -v "$ROOT/scripts/distro:/distro:ro" -v "$TGZ:/b.tgz:ro" -v "$FIX:/fx:ro" rockylinux:8 bash -c '
  set -e
  # GUI runtime (same set as smoke.sh) + basics; WSLg provides the display (Wayland/X11).
  dnf -y -q install libX11 libXcursor libXrandr libXi libxkbcommon-x11 libxkbcommon mesa-libEGL \
    mesa-dri-drivers vulkan-loader mesa-vulkan-drivers libwayland-client libwayland-egl libwayland-cursor \
    procps-ng which findutils
  dnf clean all
  mkdir -p /opt/rtlv && tar -xzf /b.tgz -C /opt/rtlv --strip-components=1 && cp -a /fx /opt/rtlv/fixtures
  printf "[boot]\nsystemd=false\n[interop]\nappendWindowsPath=false\n" > /etc/wsl.conf
  echo "export PATH=/opt/rtlv/bin:\$PATH RTLV_SLANG=/opt/rtlv/bin/slang" > /etc/profile.d/rtlv.sh'
TAR="$DIR/$NAME-rootfs.tar"
docker export "$C" -o "$TAR"; docker rm "$C" >/dev/null
"$WSL" --import "$NAME" "$DIR_WIN\\$NAME" "$DIR_WIN\\$NAME-rootfs.tar" --version 2
rm -f "$TAR"
"$WSL" -d "$NAME" -- cat /etc/redhat-release
echo "imported $NAME at $DIR_WIN\\$NAME"
