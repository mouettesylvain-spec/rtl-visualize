# Linux distribution compatibility (T52, T53b)
Tested 2026-12-10. T52: commit 6c31032 (`git archive HEAD`). T53b: working tree with the uncommitted T53a fixes (snapshot 19:42), native AlmaLinux 8 only. slang 11.0.405+2e7495bcb, Docker on WSL2 (kernel 5.15). Scripts: `scripts/distro/`.

## Release bundle
`scripts/distro/build_bundle.sh [alma8|rocky8]` -> `target/dist/rtlv-<version>-linux-x86_64.tar.gz` (21 MB): `bin/{rtlv,rtlv-app,rtlv-slang,slang}`, `BUILDINFO.txt`, `README.txt`.
Built on AlmaLinux 8.10 (glibc 2.28), Rust 1.94.0, gcc-toolset-13 (GCC 13.3) with `-static-libstdc++ -static-libgcc` for the C++ parts.

| binary | max GLIBC_ | GLIBCXX_ | NEEDED |
|---|---|---|---|
| rtlv | 2.28 | none | libgcc_s.so.1 libpthread libdl libc ld-linux |
| rtlv-app | 2.28 | none | libdl libgcc_s.so.1 libpthread libm libc ld-linux (X11/Wayland/EGL/Vulkan libs are dlopen'ed) |
| rtlv-slang | 2.27 | none | libdl libpthread libm libc ld-linux |
| slang | 2.27 | none | libpthread libm libc ld-linux |

Runs on any x86_64 glibc >= 2.28 system. Put `bin/` on `PATH` (or set `RTLV_SLANG=<bundle>/bin/slang`); `rtlv-slang` next to the executables is picked up automatically.
**slang in the bundle is built with `-DSLANG_USE_MIMALLOC=OFF`**: slang's default mimalloc malloc override crashes at start-up on glibc 2.44 (seen on Fedora 45 and Arch; see Known issues). Cost on a 10k-instance synthetic design: about 10% slower, 30% less memory.

## Results
CLI = `rtlv help`, `slang`/`rtlv-slang --version`, `rtlv build` mini_riscv (with `RTLV_SLANG` and via `PATH` only), `rtlv inspect`, UVM build of uvm_apb with `RTLV_UVM_HOME` + `rtlv uvm-tree --test base_test` identical to `tests/fixtures/uvm_apb/expected.md` (`scripts/distro/smoke.sh`, on the bare image: no packages added).
GUI = `rtlv-app --sv mini_riscv/*.sv --top rv_top --script "fit;shot=..."` under Xvfb (EL10: headless weston, Wayland), Mesa llvmpipe through GL/EGL and lavapipe through Vulkan; passes when the app exits 0, the PNG has a real picture and the build wrote a design index.

| distro | glibc | native build + `check.sh --helper` | bundle CLI | headless GUI GL (llvmpipe) | headless GUI Vulkan (lavapipe) | WSLg |
|---|---|---|---|---|---|---|
| AlmaLinux 8.10 | 2.28 | T52: PASS with workarounds (860 tests, 87/87). T53b, no workarounds: fmt, clippy and 898/898 tests PASS; compare.py FAIL on Python 3.6 (`missing_ok`), 87/87 once that is patched | PASS | PASS (Mesa 23.1.4) | FAIL: lavapipe instance init fails (also vulkaninfo) | - |
| Rocky Linux 8.10 | 2.28 | PASS (same) | PASS | PASS | FAIL (as Alma 8) | PASS as `rtlv-rocky8`, real window, llvmpipe |
| RHEL 8.10 UBI | 2.28 | not run (repos have gcc-toolset-13, git, python3.11; ninja only in CRB) | PASS | n/a: UBI repos lack Xvfb, mesa-dri-drivers, vulkan, xkbcommon-x11 | n/a | - |
| AlmaLinux 9.9 / Rocky 9.9 | 2.34 | - | PASS | PASS (Mesa 26.1.1) | PASS | - |
| RHEL 9.9 UBI | 2.34 | - | PASS | n/a: no Xvfb, libxkbcommon-x11 in UBI repos | n/a | - |
| CentOS Stream 9 | 2.34 | - | PASS | PASS | PASS | - |
| CentOS Stream 10 | 2.39 | - | PASS | PASS (weston headless, Wayland; Mesa 26.3.1) | PASS | - |
| Fedora 45 | 2.44 | - | PASS (FAIL with a mimalloc slang) | PASS (Mesa 26.2.8) | PASS | - |
| Debian 11 (EOL) | 2.31 | - | PASS | PASS (Mesa 20.3.5) | FAIL: "No DRI3 support detected" (old lavapipe on Xvfb) | - |
| Debian 12 | 2.36 | - | PASS | PASS (Mesa 22.3.6) | PASS | - |
| Ubuntu 20.04 / 22.04 / 24.04 | 2.31 / 2.35 / 2.39 | - | PASS | PASS | PASS | (host Ubuntu: see README, GPU via d3d12) |
| openSUSE Leap 15.6 | 2.38 | - | PASS | PASS (Mesa 23.3.4) | PASS | - |
| openSUSE Tumbleweed | 2.44 | - | PASS | PASS | PASS | - |
| Arch Linux | 2.44 | - | PASS (FAIL with a mimalloc slang) | PASS (Mesa 26.3.1) | PASS | - |

Without a GPU, wgpu picks GL (llvmpipe) by itself; Vulkan was forced with `WGPU_BACKEND=vulkan` to test lavapipe. A failing Vulkan row only matters on machines with no GPU, where GL works.

## Runtime packages for the GUI (desktop systems usually have them)
Minimal sets used by the smoke test (Xvfb/weston only needed for headless runs):
- RHEL/Alma/Rocky 8-9, CentOS Stream 9, Fedora: `dnf install libX11 libXcursor libXrandr libXi libxkbcommon-x11 mesa-libEGL mesa-dri-drivers vulkan-loader mesa-vulkan-drivers` (+ `xorg-x11-server-Xvfb`)
- EL10 (Wayland only, no Xorg/Xvfb): `dnf install libwayland-client libwayland-egl libwayland-cursor libxkbcommon mesa-libEGL mesa-dri-drivers vulkan-loader mesa-vulkan-drivers`; headless: `dnf install epel-release && dnf config-manager --set-enabled crb && dnf install weston`, then `weston --backend=headless --socket=wayland-9 & WAYLAND_DISPLAY=wayland-9 rtlv-app ...`
- Debian/Ubuntu: `apt install libx11-6 libx11-xcb1 libxcursor1 libxrandr2 libxi6 libxkbcommon-x11-0 libegl1 libgl1-mesa-dri libvulkan1 mesa-vulkan-drivers` (+ `xvfb`)
- openSUSE: `zypper install libX11-6 libX11-xcb1 libXcursor1 libXrandr2 libXi6 libxkbcommon-x11-0 Mesa-libEGL1 Mesa-dri libvulkan1 libvulkan_lvp` (+ `xorg-x11-server-Xvfb`)
- Arch: `pacman -S libx11 libxcursor libxrandr libxi libxkbcommon-x11 mesa vulkan-icd-loader vulkan-swrast` (+ `xorg-server-xvfb`)
- CLI only (`rtlv`, `slang`, `rtlv-slang`): nothing beyond glibc and libgcc_s.

## Native build on RHEL 8 (`scripts/distro/run_native.sh alma8|rocky8`, image `scripts/distro/Dockerfile.rhel8-build`)
Needed on top of the base image: `gcc-toolset-13` (system GCC 8 has no C++20), CMake >= 3.28 for slang (RHEL 8 has 3.26, so the Kitware 3.31.6 tarball), `git` (for slang's FetchContent, and for `git describe`: build slang from a clone, not an archive, or it reports version 11.0.0+0), `python3`, `ninja-build` (powertools, optional), and Rust as pinned by `rust-toolchain.toml` (1.94.0; the image takes it from the tree).
After T53 (working tree): the system `python3` 3.6.8 is enough apart from one open defect (`compare.py` uses `Path.unlink(missing_ok=True)`; docs/handoffs/T53a-review.md). slang's default `lib64` layout is fine for the helper. `/usr/bin/time` is no longer needed: live_scenarios measures slang's peak from `/proc/<pid>/status`. Address tests pass with a slang built without mimalloc.
`PLAIN=0` builds the old T52 workaround image (python3.11 as `python3`, plus `time`) for trees from before T53. `SLANG_LIBDIR=lib` forces `<build>/lib`. `SLANG_MIMALLOC=ON` builds the default allocator. `SRC=worktree` tests uncommitted changes.
Build time with 4 jobs: slang 5 min, `check.sh --helper` 25 min.

## Known issues and workarounds
- **slang + mimalloc on glibc 2.44** (Fedora 45, Arch; Tumbleweed also has 2.44, not tried with mimalloc): `slang` and `rtlv-slang` segfault in `free()` called from glibc's `newlocale()` before `main`, also for a normal dynamically linked build. Build slang with `-DSLANG_USE_MIMALLOC=OFF` (the bundle does). Since T53a, `rtlv` reports `slang crashed (SIGSEGV) running --version: <path>`, and a crashing helper falls back to stock with "crashed (SIGSEGV)" in the status strip (`docs/handoffs/img/t53b-fedora45-helper-crash.png`). The viewer's build-failed page still begins with "slang was not found. Install slang or set RTLV_SLANG ..." before the crash text (`docs/handoffs/img/t53b-fedora45-slang-crash.png`, planned for T54).
- **EL8 lavapipe** (Mesa 23.1.4): `vkCreateInstance` returns VK_ERROR_INITIALIZATION_FAILED, so no Vulkan without a GPU; GL/llvmpipe works and is chosen by default.
- **WSLg with an EL8 distro**: real window, but software rendering (llvmpipe): EL8 Mesa has no `d3d12` Gallium driver, so the WSL GPU path is not used. Distros whose Mesa has d3d12 (Ubuntu 22.04+, Fedora) use the GPU.
- **UBI 8/9**: CLI works; the GUI needs packages that only the full RHEL repositories have (subscription).
- **Debian 11**: EOL, `deb.debian.org` returns 404 for updated packages; use `archive.debian.org` (smoke.sh does).
- **Minimal images** (rockylinux:8 without `find`, Tumbleweed without `awk`, `diff` missing): not a bundle problem; the smoke script uses plain bash.
- Fixed in T53a: tests that assumed large heap addresses (`relocated_addresses_give_identical_keys_and_bytes`, 9 compare.py cases) now pass with a slang built without mimalloc.

## WSL distro `rtlv-rocky8`
`scripts/distro/wsl_import.sh`: Rocky Linux 8 rootfs (docker export) with the GUI runtime and the bundle in `/opt/rtlv` (fixtures in `/opt/rtlv/fixtures`), imported to `%LOCALAPPDATA%\rtlv-wsl\rtlv-rocky8` (WSL 2, 716 MB vhdx).
Run: `wsl.exe -d rtlv-rocky8 --cd / -- bash -lc 'rtlv-app --sv /opt/rtlv/fixtures/mini_riscv/*.sv --top rv_top'`. Screenshot: `docs/handoffs/img/t52-wslg-rocky8.png`.
Remove: `wsl.exe --unregister rtlv-rocky8`, then delete `%LOCALAPPDATA%\rtlv-wsl`.

## Reproduce
```bash
scripts/distro/run_native.sh alma8          # RHEL 8 native build + scripts/check.sh --helper (SRC=worktree for uncommitted work)
scripts/distro/build_bundle.sh alma8        # target/dist/rtlv-<ver>-linux-x86_64.tar.gz
scripts/distro/run_matrix.sh [labels...]    # smoke.sh in each distro; results in target/distro-tmp/matrix/out
scripts/distro/wsl_import.sh                # WSL distro rtlv-rocky8
```
Env: `RTLV_SLANG_SRC` (slang checkout, cloned, never modified), `RTLV_UVM_HOME` (mounted read only), `JOBS`. Scratch: `target/distro-tmp/` (about 19 GB per build base).
