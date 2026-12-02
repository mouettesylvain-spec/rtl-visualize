# errors
**Top:** (none; each file is validated individually and MUST make slang fail)
Files: `syntax_missing_endmodule.sv` (syntax error), `syntax_bad_token.sv`, `elab_unknown_module.sv` (unknown module instance), `elab_width_port.sv` (undeclared identifier + bad port name), `elab_dup_def.sv` (duplicate module definition).
Purpose: diagnostic tests (frontend must report errors with file/line/severity and not panic).
