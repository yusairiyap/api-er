# Log columns: a table view of the parts that matter

Status: awaiting approval, 2026-12-28.

**Why:** long lines, such as Windows event XML, hide the few parts someone is after. Show those as columns, live, without anyone writing a pattern.

**Goal:** someone who has never written a regex gets `time | app | message` out of their own logs in under a minute.

**Not in this:** grouping and counting, typed templates or regex, sorting by a column, changing what the filter does.

## What someone sees

- A **Table** button in the log toolbar switches between lines and columns. The first time, it opens the column chooser.
- **Chooser:** the fields found in a sample line, each with its value. Tick to add, type over the name, drag to reorder. The table below it updates at once. A right click on a line opens the chooser with that line as the sample.
- **Select the text** for what is not found: select part of a line, right click, **Add as column**, name it.
- **Table:** time first, then the columns. A line's colour mark stays. A click on a row does what a click on a line does now, so the full text is one step away.
- A line with none of the columns shows as it is, across them, muted. Nothing disappears.

## How fields are found

- XML: element text and attributes (`Provider Name`, `EventID`, `Data`).
- JSON, also after other text: keys, nested ones as `a.b`.
- `name=value` and `[Name: value]`.
- A column has a name and one or more ways of finding its value. Ticking a field under a name that exists adds a way, so lines of different shapes fill the same column.
- **Selection** keeps the fixed text just before and after what was selected, and takes what is between. When the text before is not in a line, that line has no value.
- A field several times in one line: the values joined with `, `.
- A value over several lines: its first line in the table.

## Behaviour

- Filter, chips, levels, pause, time range and following an answer work on the whole line, as now.
- Columns and table on or off are kept with the log tab, like the chips, and go with saved logs in an export.
- "Copy shown lines" in the table copies the columns, separated by tabs.
- Values are read only for rows on screen, so a busy log stays fast.

## Approaches

- **Ticks from found fields, then selection** (picked): easiest for structured lines, and selection covers the rest.
- Selection alone: works on any text, but a guessed pattern can miss lines worded differently.
- Typed templates: exact, but has to be learnt.

## Left to the builder

Widths (starting from the content, draggable), the look of the chooser, how much text around a selection is kept.

## Constraints

Parsing lives in `crates/core` with tests; new saved fields `#[serde(default)]`; colours from `skin(cx)`; sizes in `rems`.

## Branch

`log-columns`, on top of `version-1-2` while yusairiyap/api-er#2 is open; its own pull request.
