# Log columns Implementation Plan

**Goal:** a table view of logs whose columns are ticked from found fields, or selected in a line.

**Architecture:** finding fields and values is pure code in `crates/core/src/columns.rs`. `Look` keeps the
columns and whether the table is on. `crates/app/src/log_table.rs` (a module of `logs_view.rs`) draws the
header, the cells and the chooser; rows, clicking and opening stay in `log_lines.rs`.

**Spec:** `docs/superpowers/specs/2026-12-28-log-columns-design.md`

## Review focus

- A very long line: only its first 64 KB are read.
- Text that looks like a tag or a brace but is not XML or JSON: no fields, no panic.
- Non-ASCII text around a selection: cut on character boundaries.
- Saved looks without columns still load.

## Tasks

1. **Core** `columns.rs`: `Rule { Field(String), Between { before, after } }`, `LogColumn { name, rules, width }`,
   `fields(&str) -> Vec<(String, String)>`, `LogColumn::value(text, &fields) -> Option<String>`,
   `between(text, range) -> Option<(Rule, String)>` (the rule and a name to suggest). Unit tests.
2. **Saved:** `Look.columns`, `Look.table`, both defaulted.
3. **View:** table rows, header with draggable widths, chooser panel, "Add as column", tab-separated copy.
   Window test: tick, table on, select, kept with the log.
4. **Release notes,** check, push, pull request.
