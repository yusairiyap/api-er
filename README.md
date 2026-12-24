<p align="center"><img src="docs/banner.png" alt="api-er: a request and its answer, a load test and live logs"></p>

<p align="center">
  <a href="https://github.com/yusairiyap/api-er/releases/latest"><b>Download for Windows</b></a>
  &nbsp;·&nbsp; one 30 MB file &nbsp;·&nbsp; nothing to install &nbsp;·&nbsp; free and MIT licensed
</p>

# api-er

Test an API and see at once how it went: the dash in the name **smiles when the answer is good and frowns when it is not**. Requests, scripts, load tests and live logs sit in one small window that keeps up with you.

## Fast, because it is Rust all the way to the pixels

api-er is a native program. There is no Electron and no browser inside: it is written in Rust and drawn by your graphics card with [GPUI](https://www.gpui.rs).

| | |
| --- | --- |
| **Opens in** | about half a second |
| **Memory** | about 98 MB with its window open |
| **Size** | one 30 MB exe |
| **Account, cloud, telemetry** | none, your requests are files on your disk, secrets encrypted |

<sub>Version 1.1.0 with no data yet, measured on one Windows 11 laptop. Yours will differ a little.</sub>

## What you will like

- 🙂 **Answers at a glance.** Status, time, size and tests in one line. Body as pretty, raw or hex, a timing waterfall, and a full log ready to paste into a ticket.
- 🧳 **Bring your Postman work.** Import collections, environments and zips, and export them again. Drag a request out of the window to share just that one, and drop a file on a folder to take it in. `pm.*` scripts run before and after a request. Or paste a cURL command into the address bar.
- 🚀 **Load tests, built in.** Choose the users and the seconds, and watch speed, errors and spread draw themselves live.
- ✅ **Run a whole folder.** In order or in parallel, with CSV or JSON data. Drag requests to set their turn.
- 📜 **Logs beside your requests.** Follow files, folders and AWS CloudWatch together, coloured while they come in. Send a request and its logs show the lines with its id.
- 🔍 **Find the line that matters.** Show some words, hide others, each with a colour of its own, and click one to jump from line to line. Save logs with their filter under a name, or hand them to someone as a file.
- 🔤 **It finishes your sentence.** Variables, `pm.*` and values you sent before are suggested as you type. Rest on a `{{variable}}` to see its value.
- 🗂️ **Tabs that behave.** Pin, group, drag to an edge to split. Close the app with work unsaved and it is all there next time.
- 🔑 **Signing in is handled.** OAuth 2 with your browser, client credentials or a password, renewed when it ends. Client certificates by host, and a tab for your cookies. An AWS MFA code lasts 12 hours, also when you close the app.
- 🎨 **Yours to look at.** Light or dark, solid or frosted glass, any accent, any size. Simple mode hides what you do not need, power mode shows it all.
- 🔌 **Telnet too**, with steps and expected replies, a field for each part of a message and control characters shown by name, for the machines that never learned HTTP.

## Get it

1. Download `api-er.exe` from the [latest release](https://github.com/yusairiyap/api-er/releases/latest).
2. Open it. That is all.

The exe is not signed yet, so Windows may ask whether you trust it: *More info*, then *Run anyway*. You can also build it yourself. Install [Rust](https://rustup.rs) and the Visual Studio C++ build tools with a Windows SDK, then:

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
| Ctrl+= Ctrl+- Ctrl+0 | Size of the text under the pointer, or of the whole window |
| Ctrl+Shift+L | Light or dark |

## Your data

Everything is plain JSON in `%APPDATA%\api-er`. For a portable copy, make a folder called `data` next to the exe.

**Secrets are encrypted on disk**, with a key Windows keeps for your account: secret variables, passwords and tokens under Auth, and headers, fields and addresses with a telling name such as `Authorization` or `api_key`. They are masked on screen and left out of exports unless you ask. What you type into a body, a script or a note is saved as text, so use a secret `{{variable}}` there.

Because only your Windows account can read them, copied files open on another computer without their secrets. To take those along, export with secrets switched on and keep that file safe: in it they are text.

The same goes for OAuth 2 tokens, cookies and the passphrases of client certificates. The certificate files stay where you keep them.

**What api-er asks by itself:** once a day it asks GitHub for the number of the latest version, and tells you when there is a newer one. The question holds nothing about you or your work, and nothing is downloaded. Switch it off under Settings, Data. You can also ask by hand under Settings, About.

For CloudWatch, api-er uses your existing AWS profiles and never stores your AWS access keys. The session an MFA code opens is kept, encrypted, until it ends after 12 hours. Forget it sooner under Settings, Secrets.

## Contributing

Start with [CLAUDE.md](CLAUDE.md). It maps the code for people as well as AI assistants. What changed is in [CHANGELOG.md](CHANGELOG.md), and how api-er looks in pictures is in [docs/BRAND.md](docs/BRAND.md).

MIT licensed. Bundled fonts (Figtree, JetBrains Mono) are under the SIL Open Font License. Scripts can use moment and lodash, both MIT; their licences are in `crates/core/vendor`.
