# T53a review (qa, T53b): re-run on AlmaLinux 8 without the T52 workarounds
Setup: snapshot of the working tree at 19:42 (`scripts/distro/run_native.sh` with `SRC=worktree`, plain image). System `python3` is 3.6.8, there is no `/usr/bin/time`, slang uses its default layout (`lib64/libsvlang.a`) and is built without mimalloc (addresses have 8–9 digits).

| item | result |
|---|---|
| 1 lib/lib64 | PASS: `scripts/build_helper.sh` built the helper against the `lib64` slang build. |
| 3 Python 3.6 | **FAIL**: `helper/test/compare.py` lines 210 and 246 use `Path.unlink(missing_ok=True)`, which needs Python 3.8. It fails right after `PASS hier.sv` with `TypeError: unlink() got an unexpected keyword argument 'missing_ok'`, so `scripts/check.sh --helper` exits 1. Fix: `if p.exists(): p.unlink()`, or `try: p.unlink() except FileNotFoundError: pass`. With only those two calls patched (a scratch copy), compare.py passes 87/87 on Python 3.6.8. The python:3.6-slim self-test did not reach these lines. |
| 6 structural addresses | PASS in compare.py (87/87 with 8–9 digit addresses, via the patched copy). The type_params.rs result is in docs/handoffs/T53b.md. |
| 5 crash message | See docs/handoffs/T53b.md (Fedora 45, mimalloc slang). |
