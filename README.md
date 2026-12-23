<p align="center"><img src="crates/app/assets/icon.svg" width="96" alt=""></p>

# api-er

A small, fast, cheerful API testing tool for Windows. Send a request and the dash in the name smiles or frowns at the answer.

![A request and its answer](docs/request.png)

## What it does

- **Requests**: HTTP and telnet. Params, auth, headers, body, notes, saved examples, copy as cURL or C#. Paste a cURL command into the address bar.
- **Scripts** before and after, with Postman's `pm.*` functions.
- **Responses**: pretty, raw or hex body, headers, tests, a timing waterfall, and a full log ready to copy.
- **Runner**: run a folder in order or in parallel, with CSV or JSON data. Or load test it and watch speed, errors and spread live.
- **Logs**: follow files, folders and AWS CloudWatch (live or Logs Insights), together or side by side. Save them with a request. An AWS account with MFA asks for the code.
- **Tabs**: pin them to their own row, drag to reorder, drag to an edge to split.
- **Import and export** Postman collections, environments and zips.
- **Simple or power mode**, light or dark, solid or frosted glass, seven accents or your own, any size.

![A load test](docs/load.png)

## Get it

Download `api-er.exe` from [Releases](https://github.com/yusairiyap/api-er/releases), or the newest build from the [Actions](https://github.com/yusairiyap/api-er/actions) page. It is one file, nothing to install.

To build it yourself on Windows, install [Rust](https://rustup.rs) and the Visual Studio C++ build tools with a Windows SDK, then:

```
cargo run --release -p api-er
```

## Keys

| Keys | Does |
| --- | --- |
| Ctrl+Enter | Send, or stop |
| Ctrl+K | Jump to anything |
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New, close, reopen tab |
| Ctrl+Tab | Next tab |
| Ctrl+S | Save |
| Ctrl+Z, Ctrl+Y | Undo, redo in variables, headers and other tables |
| Ctrl+\\ | Split right |
| Ctrl+B, Ctrl+E, Ctrl+` | Sidebar, variables, console |
| Ctrl+O | Import |
| Ctrl+= Ctrl+- Ctrl+0 | Size |
| Ctrl+Shift+L | Light or dark |

## Your data

Everything is plain JSON in `%APPDATA%\api-er`. For a portable copy, make a folder called `data` next to the exe.

Secret variables are masked on screen and left out of exports unless you ask, but they are **stored as plain text** in that folder. Prefer short-lived tokens. For CloudWatch, api-er uses your existing AWS profiles and never stores AWS keys.

## Contributing

Start with [CLAUDE.md](CLAUDE.md). It maps the code for people as well as AI assistants.

MIT licensed. Bundled fonts (Figtree, JetBrains Mono) are under the SIL Open Font License. Scripts can use moment and lodash, both MIT; their licences are in `crates/core/vendor`.
