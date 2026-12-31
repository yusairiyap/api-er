# api-er

Desktop API testing tool in Rust, drawn with GPUI (`gpui-kit`). The name is always lowercase with a dash.

Goals, in order: easy and happy to use, fast, small, complete. When they clash, the earlier one wins.

## Map

```
crates/core   the engine, no UI. Tested without a window.
  model.rs      Request, Folder, Collection, Environment, Exchange (one send and its result)
  vars.rs       {{variables}}, scopes, $dynamic values
  complete.rs   what to suggest while typing: variables, pm.*, script words
  send.rs       Job -> scripts, HTTP or telnet, scripts -> (Exchange, Scope). The one way to send.
  http.rs       reqwest, per-phase timing, client cache
  oauth.rs      OAuth 2: grants, PKCE, the sign-in answer on a local port, tokens and their renewal
  cookies.rs    the cookie jar every request shares
  certs.rs      client certificates by host
  trace.rs      the value of an answer that its logs follow
  update.rs     asks GitHub for the latest version
  telnet.rs     steps, expected replies, negotiation, names of control bytes, messages cut in parts
  script.rs     pm.* in QuickJS; the JS half is prelude.js, bundled libraries are in vendor/
  runner.rs     functional runs and load tests, histogram
  columns.rs    the fields of a log line, and what a table column takes from it
  logs.rs       following files, what to colour in a log, filters; cloudwatch.rs for AWS (own SigV4, no SDK, MFA sessions)
  insights.rs   the CloudWatch query language: colours and suggestions
  span.rs       the time a query covers
  history.rs    undo and redo for lists
  past.rs       values sent before, per name, never secrets
  postman.rs    import and export, v2.1 format; api-er's extras sit under "_apier"
  curl.rs codegen.rs transcript.rs   cURL in, cURL/C# out, the copyable full log
  store.rs      settings, session, JSON files on disk
  vault.rs      seals the secrets in those files with the Windows account (DPAPI), opens them when read
crates/app    the window
  main.rs       start-up, fonts, embedded icons
  shell.rs      title bar, rail, panes and tabs, shortcuts, session. Handles every `Go`.
  state.rs      AppState: the only owner of saved data. Views change data through its methods.
  ui.rs         imports and small helpers used everywhere (icon, tool, segmented, ask, confirm, toast)
  theme.rs      Skin: all colours. The component library's theme is derived from it.
  mood.rs       the dash that smiles
  suggest.rs    suggestions on screen and coloured {{variables}}: `line` + `field` for one-line inputs, `text`/`script` + `code` for editors
  peek.rs       the value of a variable under the pointer, for every field drawn by suggest.rs
  request_view.rs response_view.rs   a request tab; repeat.rs sends it many times
  runner_view.rs logs_view.rs details.rs settings_view.rs   the other tabs (details.rs also has the variables pane)
  log_lines.rs  the lines inside logs_view.rs: opened in place or in a popup, selected like text, panned
  log_chips.rs  the filter chips of logs_view.rs: menu, colour, dragging
  log_table.rs  the same lines as a table: header, cells, choosing columns
  color_card.rs their colours   range_picker.rs  the time a query covers
  log_list.rs   the logs in the left panel: saved ones and those beside requests
  float.rs      menus and tooltips: ours, so they are themed and fade out too
  env_menu.rs   the environment picker with its search
  zoom.rs       Ctrl with +, - or the wheel over an editor, an answer or a log: the size of that text
  wheel.rs      how far a notch of the mouse wheel goes
  usage.rs      processor and memory in the status bar
  soft.rs       text that does not fit a field: faded where it is cut, glides under the pointer
  tray.rs       the icon beside the clock with its menu, and waking the api-er that waits there
  log_text.rs   coloured logs   frost.rs  the glass behind a frosted window, no flicker while resizing
  shots.rs      takes the pictures for promotion, see docs/BRAND.md
  sidebar.rs console.rs jump.rs wizard.rs transfer.rs save_dialog.rs kv.rs auth.rs cookies_view.rs
vendor/gpui_renderer_d3d11   the library that draws on Windows, with two small changes for memory (see its README)
```

## Run and check

```
cargo run -p api-er
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

- Small change (a colour, wording, spacing, one view)? Do not run the tests, clippy or a round of screenshots. Run `cargo fmt --all` and `cargo test -p api-er window_tests` (that opens the whole window in memory), build the release exe, and hand it over: the user tries it, and CI runs every check on a push to main or a pull request. Run everything for changes to sending, scripts, import/export or saved files, and for large ones.
- The user tries work done in a cloud session on their Windows PC with the desktop shortcut "api-er latest" (`tools/latest.ps1`): it fetches, picks the newest branch that has work `main` does not, builds it and runs it. Keep `Cargo.lock` committed, the build is `--locked`. `tools/latest.ps1 -Shortcut` makes the shortcut again.
- Every session works on its own branch from the latest `main`, named after the change (`cookie-manager`), never on `main` itself. When it is done: commit, push, open a pull request filled in from `.github/pull_request_template.md` and titled `GIT#n - <changes>`, and tell the user the branch name. The user tries it and merges; do not merge unasked. `n` is one more than the number of pull requests ever opened, closed ones included: count the lines of `git ls-remote origin 'refs/pull/*/head'` and add one.
- Tests never show a window on the user's screen. `window_tests.rs` drives the real window without one: clicks, keys, drags and what is where, but no pixels. Give an element `.test_support()` to find it. Start the exe or take over the screen only when the user asks.
- `API_ER_HOME=<folder>` uses another data folder. Always set it when trying things, so real data stays untouched.
- The release exe has to be built on Windows, because GPUI compiles its shaders with `fxc.exe`. CI does this on every push. From Linux, `cargo check -p api-er --target x86_64-pc-windows-gnu` at least type-checks the Windows build (needs `mingw-w64`).
- To see it on a machine without a screen: `Xvfb :7 -screen 0 1440x900x24 &`, a software Vulkan driver (`mesa-vulkan-drivers`), `DISPLAY=:7 cargo run -p api-er`, then `xdotool` to click and `import -window root shot.png`. Look at the picture, light and dark, after a large visual change.
- Release: raise `version` in `Cargo.toml` (and run a build, for `Cargo.lock`), add its section to `CHANGELOG.md`, push, wait until CI is green, then tag `v<version>` and push the tag. CI publishes the exe with that section as its notes.
- Banners, screenshots and anything else for promotion: follow `docs/BRAND.md`. `shots.rs` takes real pictures of the app without showing it, `tools/banner.ps1` draws the banner.

## Rules

- Core knows nothing about the UI. Logic worth testing goes in core.
- Never block the UI thread. Network goes on `RT` (tokio), heavy CPU on `cx.background_executor()`, and results come back with `this.update`.
- Batch bursts: runner results and log lines are drained together, one redraw per batch. Long lists use `uniform_list`.
- Saved data changes only through `AppState`, which saves and notifies. A view asks the shell for something with `state.go(Go::…)`.
- Calling `update` on an entity that is already updating panics. If a child may call back into its parent, use `cx.defer` or `window.defer`.
- Dialog builders run on every frame. Create inputs before `open_dialog`, not inside it.
- Pre-request scripts see the request as written, with `{{variables}}` unresolved, like Postman. Variables go in after the last one.
- Colours come from `skin(cx)`, never hex in views. Shades go from `bg` (behind everything) to `well` (tab strips, code, response, sidebar), `surface` (cards), `raised` (inputs, hover). `glass` is `well` for the side panes: it and `bg` turn see-through when the window is frosted, so never put a second fill of `bg` on top.
- A drag hint must show the space the drop will really take: `landing()` in shell.rs mirrors `place()`.
- Draw fields with `entry` and `area`, menus with `.dropdown_menu`/`.context_menu` and tooltips with `.tip`, all from ui.rs. The library's own menus are the system's and do not fade.
- Wrap an editor or anything in `CODE_FONT` that can be long in `zooms`, so its text can be zoomed.
- What pops up also fades out: keep it for `LEAVE` and draw it with `unpop`.
- Sizes are `rems` so the interface scale works. Chart hues are colour-blind checked in their order; do not reorder or cycle them.
- Words: sentence case, few, plain. An icon with a tooltip beats a label, a picture beats a paragraph. An empty state says what to do next. Errors say what happened and how to fix it.
- Motion answers something the person did, is under 300 ms, and respects `settings.animations`. Use `animate`, `reveal`, `slide` or `pop` from ui.rs. Never on rows of a list that scrolls or on incoming log lines.
- Simple mode only hides. A tool toggle never removes data, and anything a request already uses stays visible.
- Files on disk must keep loading: new fields get `#[serde(default)]`, renamed ones an alias.
- New icon: use `IconName::X`. If the `icons_are_embedded` test complains, add it to `icon_assets!` in `main.rs`.
- Secrets: masked in inputs, left out of exports by default, redacted in copied logs when the setting is on, and sealed on disk. `Store` does the last for every file it writes, by the rules in `secrets()` in `vault.rs`: a new kind of secret needs a rule and a line in its tests there. Never write saved data around `Store`.

## Recipes

- **A setting**: field and default in `store.rs`, a row in `settings_view.rs`, read it with `settings(cx)`.
- **A tool that power mode has and simple does not**: field in `Tools` and `Tools::preset`, a chip in `settings_view.rs`, and check it where the tool appears.
- **A tab type**: variant in `Go` and in `Content` (shell.rs), open it with `self.show(..)`, give it a name and icon in `tab()`.
- **A request section**: variant in `Section`, list it in `sections()`, draw it in `render`, and collect edits in `pull()`.
- **A `pm.*` function**: usually only `prelude.js`, plus a test in `script.rs`.
- **A library for scripts**: the minified file and its licence in `vendor/`, a line in `library()` in `script.rs`, its name in `require` in `prelude.js`.
- **A protocol**: `Protocol` in `model.rs`, a module filling an `Exchange`, a branch in `send.rs`. The runner, console, history and logs then work with it as they are.

## Not there yet

Roughly in order of use: `pm.execution.setNextRequest`, `CryptoJS.AES`, WebSocket and SSE, OpenAPI import, load test history to compare runs.
