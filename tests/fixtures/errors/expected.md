# Expected
Every file produces >=1 error diagnostic from slang (exit code non-zero). Frontend must surface them as diagnostics with locations; partial DB output is optional.
- syntax_missing_endmodule.sv: parse error (expected `endmodule`).
- syntax_bad_token.sv: parse error near `assign x = ;`.
- elab_unknown_module.sv: unknown module `nope` (no --ignore-unknown-modules).
- elab_width_port.sv: undeclared identifier `undefined_sig`; named port `.zz` does not exist on `child`.
- elab_dup_def.sv: module `dup` defined twice.
