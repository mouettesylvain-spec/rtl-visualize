#!/usr/bin/env bash
# Run smoke.sh for the bundle in a matrix of distro containers (host side).
#   scripts/distro/run_matrix.sh [label...]     (default: all; labels below)
# Needs target/dist/rtlv-*-linux-x86_64.tar.gz (build_bundle.sh). Results: target/distro-tmp/matrix/
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
UVM="${RTLV_UVM_HOME:-/home/pc/uvm-1.2}"
declare -A IMG=(
  [alma8]=almalinux:8 [rocky8]=rockylinux:8 [ubi8]=registry.access.redhat.com/ubi8/ubi
  [alma9]=almalinux:9 [rocky9]=rockylinux:9 [ubi9]=registry.access.redhat.com/ubi9/ubi
  [stream9]=quay.io/centos/centos:stream9 [stream10]=quay.io/centos/centos:stream10
  [fedora]=fedora:latest [debian11]=debian:11 [debian12]=debian:12
  [ubuntu2004]=ubuntu:20.04 [ubuntu2204]=ubuntu:22.04 [ubuntu2404]=ubuntu:24.04
  [leap15]=opensuse/leap:15 [tumbleweed]=opensuse/tumbleweed [arch]=archlinux:latest)
ORDER=(alma8 rocky8 ubi8 alma9 rocky9 ubi9 stream9 stream10 fedora debian11 debian12
       ubuntu2004 ubuntu2204 ubuntu2404 leap15 tumbleweed arch)
TGZ="$(ls -t "$ROOT"/target/dist/rtlv-*-linux-x86_64.tar.gz | head -1)"
M="$ROOT/target/distro-tmp/matrix"; mkdir -p "$M/out"
FIX="$ROOT/target/distro-tmp/src/tests/fixtures"; [ -d "$FIX" ] || FIX="$ROOT/tests/fixtures"
rm -rf "$M/bundle" && mkdir -p "$M/bundle" && tar -xzf "$TGZ" -C "$M/bundle" --strip-components=1
# Run a copy of the scripts: bash reads a script while running it, so editing smoke.sh
# during a matrix run would break the container in flight.
rm -rf "$M/scripts" && cp -r "$ROOT/scripts/distro" "$M/scripts"
uvm=(); [ -d "$UVM/src" ] && uvm=(-v "$UVM:/uvm:ro")
labels=("$@"); [ ${#labels[@]} = 0 ] && labels=("${ORDER[@]}")
for l in "${labels[@]}"; do
  echo "=== $l (${IMG[$l]})"; rm -f "$M/out/$l"*
  docker run --rm --name "rtlv-smoke-$l" -e GUI="${GUI:-1}" -e HOSTID="$(id -u):$(id -g)" -v "$M/bundle:/bundle:ro" \
    -v "$FIX:/fixtures:ro" "${uvm[@]}" -v "$M/out:/out" \
    -v "$M/scripts:/distro:ro" "${IMG[$l]}" bash /distro/smoke.sh "$l" > "$M/out/$l.log" 2>&1
  tail -1 "$M/out/$l.log"
  for p in "$M/out/$l"-*.png; do [ -f "$p" ] && python3 -I "$ROOT/scripts/distro/pngcheck.py" "$p"; done
done
