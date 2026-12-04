# T28 review: repro of defects and test gaps

## 1. Branching recursive instantiation exhausts memory (HIGH)
```systemverilog
module leaf (input logic a, output logic y); mid u_r (.a(a), .y(y)); endmodule
module mid (input logic a, output logic y); logic t;
  leaf l0 (.a(a), .y(t)); leaf l1 (.a(t), .y(y)); endmodule
module top (input logic a, output logic y); mid u_mid (.a(a), .y(y)); endmodule
```
- `slang t.sv --top top --ast-json out.json`: prints "infinitely recursive instantiation", keeps running; 7.2 GB max RSS when stopped at 20 s (stock and helper). Run it under `ulimit -v`.
- Test (capped at 3 GB, asserts < 500 MB, sees 1.47 GB): `branching_recursion_does_not_exhaust_memory --ignored`.
- A newer save does supersede it (`a_fix_supersedes_a_runaway_recursive_build`, recovered in 1.8 s under a cap); without one nothing stops it. Self-recursion with one instance per level ends quickly.
- Ideas: address-space limit and/or wall-clock limit on the child. `--max-hierarchy-depth 16` ended in 0.4 s / 55 MB (32 did not help under a 4 GB cap); a low depth may reject legitimate designs.
- Not tried: uncapped through the viewer for long; what the helper-to-stock fallback does after an out-of-memory exit.

## 2. Non-UTF-8 byte in a string literal (HIGH)
`printf 'module top (input logic a);\n  initial $display("d\xe9bit");\nendmodule\n' > t.sv; rtlv build t.sv --top top --cache db`
-> `invalid slang AST JSON: invalid unicode code point`. Live: "unusable slang output", every later save fails while the byte is there. The same byte in a comment is only a warning. Test: `a_latin1_byte_in_a_string_literal --ignored`. Whether the batch path did this before T14 was not checked.

## 3. Viewer memory on CVA6 (MEDIUM)
`scripts/live_measure.py saves WORK --cva6 ~/rtl-designs/cva6 --saves 30` (leaf edits in alu, ex_stage, load_unit). RSS 544, 682, 839, ... 1829 MB, oscillating 1.5-2.1 GB (peak 2147 over 90 saves). With `MALLOC_ARENA_MAX=1` in the environment: 393 then 414 MB, median 1391 ms (unchanged within noise). Ideas: cap arenas at startup (`mallopt`) or `malloc_trim` after a swap.

## 4. Intermittent `dead_entries_are_removed_and_open_directories_are_not_trusted` (LOW, test only)
Line 120 binds and drops a listener; line 125 expects nobody there. `nobody_listening...`, `the_viewer_watching...` and `malformed_messages...` spawn `rtlv` in parallel threads. A child forked while the listener is open owns a copy of the fd until `execve` (CLOEXEC acts only then), so connect and write succeed and `send` returns true.
Evidence (scratch program using `rtlv_cli::ipc`): (a) child held 1.5 s in `pre_exec`: after `drop`, /proc shows the socket held by that not-yet-exec'd child and `send` returns true; after exec, false. (b) bind+drop+send for 20 s: 0 of 162241 true without spawners, 14524 of 93008 with 8 threads spawning `/bin/true`.
The real test binary: 0/300 failures idle, 2/300 under 24 busy loops (both at notify.rs:125), 0/300 with `--test-threads=1` (the load had expired by then, so (b) is the real control).
Fix for the owner of rtlv-cli tests: plant the dead socket so that no live fd can exist when children spawn (e.g. retry `send` until false with a deadline), or serialise this test with the spawning ones. Product impact: at worst one hint is "delivered" to a closing socket.

## 5-7 (LOW)
- Open pin location: `leaf u (\n .a(a),\n .y()\n );` with `u` on line 5 and `.y()` on line 7: `issue_report` gives line 5. CVA6 instr_queue `.usage_o ()` at line 495 is listed as 488.
- `RTLV_SLANG_HELPER=/bin/false rtlv build tests/fixtures/hier.sv --top top --cache D`: success, no word about the helper.
- Three SIGKILLs of the viewer during a build left three `/tmp/rtlv-live-*` directories (attributed by timestamp; removed).
- `a_received_neovim_address_is_where_open_in_editor_goes` failed (t20.rs:698) with TMPDIR under a ~110 character path and passed with the default; cause inferred, not isolated.

## Acceptance criteria against tests (by test names and targeted search, not a line audit)
- T15 "`slang --version` queried once per process": no test found.
- T15/T16 recursion tests use one instance per level (see 1); the mid-edit corpus breaks only the top file. Child-file breakage, directory removal/swap, delete/restore, symlinks, /mnt end to end were untested before; now in live_scenarios.
- T16 save-to-view test only asserts < 5 s (target 1 s); no gate for CVA6 3 s or supersede 200 ms (measured by script, not in check.sh). T16 handoff: swap deferral during delete confirmation unverified; still so.
- T21/T24 CVA6/Ibex tests pass without running unless `RTLV_*` variables are set. Run here with fresh builds: pass (Ibex 143 issues 0 warnings; CVA6 330, 25; Ibex edit scenarios moved 0 boxes).
- T23 cost limits (cache < 2x, module stage < +100 ms): measurements in the handoff only, no test; not re-measured.
- T25 "snippets read off the UI thread": no test found.
- T14 VS Code preset, T20 VS Code extension and a real Neovim UI, T27 native window (screenshots show the embedded form only): never verified by anyone. The user should look.

## Issue sample method
Seed 28 over `issue_report` output of fresh helper builds: CVA6 cv32a65x 12 undriven, 7 unread, 3 open output, 4 unused; Ibex 6 unread, 3 open output (it has no warnings). `zip_gen` came up in both ALU specializations. Each was checked against the source and the configuration (ZKN, MmuPresent, DclsEn, RVZCMT, Sdtrig, RVS, FpPresent off; XLEN 32); partial bit ranges of `commit_instr_i`, `resolved_branch_i[2:0]` and `obi_mmu_ptw_rsp[0]` match the struct layouts. The lzc `index_nodes[383:378]` verdict rests on the tree shape, not on its parameter values.
