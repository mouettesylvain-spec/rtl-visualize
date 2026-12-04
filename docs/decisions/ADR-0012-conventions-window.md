# ADR-0012 Conventions window and format-preserving edits
Accepted (user request, 2026-12-03). Amends 04, 06.
- A separate conventions window (View menu): Workspace, User, Presets (read-only, copy to user/workspace), raw file with line errors; per rule: source file, override status, match preview; undo; reload on external change.
- Editing or removing one rule changes only that `[[bundle]]` block; all other bytes, including comments, are preserved. A file that does not parse is never written.
