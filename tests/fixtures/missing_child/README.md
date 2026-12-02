# missing_child
**Top:** `mc_top`   **Extra slang flags:** `--ignore-unknown-modules`
Purpose: instance of a module with no source definition (must surface as Unresolved, not an error).
Note: the flag above is for raw slang invocations (scripts/validate_fixtures.sh). `SlangConfig::argv` in rtlv-frontend already adds it; do not also pass it via `SlangConfig::extra_args` (slang fails on a duplicate).
