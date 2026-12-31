# Changelog

Versions are `major.minor.patch`: patch for fixes, minor for new things, major when saved files or exports stop working with older versions.

## 1.2.0

- **Drag filter chips** to put them in your order, which is saved. Drop one on another group to change what it does.
- **Colors** in a chip's menu: more ready colours, and Custom for any other.
- **Choose the time of Log Insights queries** from the toolbar: the last minutes, hours or days, or from one day and time to another. It holds for that tab until you reset it, and the add and edit dialog picks the log's own the same way.
- **Choose what counts as an error or a warning**: right click Warnings or Errors in the logs.
- **A new time range shows that it is searching**, and the refresh choice is in its picker.
- **CloudWatch lines are ordered by the time written in them**, not by when they were collected.
- **Warnings shows only warnings**, no longer errors too.
- **The time picker shows only while a query log is switched on**, and says which logs it is for when live ones are beside them.
- **Logs as a table.** Tick the fields api-er finds in XML, JSON and `name=value` lines, or select any part of a line and add it as a column. Clicking a row still opens the whole line.
- **Control bytes in TCP messages show by name**, with STX and ETX around a message beside its fields, and Backspace in an empty part removes it.
- **`pm.environment.name` works in scripts**, so ones that check which environment is selected run as they do in Postman.
- **Import your data** is up front when api-er starts for the first time.

## 1.1.0

- **OAuth 2** under Auth, for a request, a folder or a collection: sign in with your browser, client credentials or a password. It shows when the token ends and renews it by itself.
- **Cookies** have their own tab: see, add, change and delete them, by site. They are kept between starts, encrypted.
- **Client certificates** by host, as PFX, P12 or PEM, under Settings.
- **Logs follow the answer.** Send a request and its logs show the lines with its id. api-er picks the value, or you choose one, such as `referenceId`.
- **Show or hide lines** with a switch before the filter field. Use both at once, and turn one into the other with a click.
- **Refresh logs** by hand, and choose how often they are looked at.
- **Logs stay as you left them**: which ones are switched off, the filter chips, level and columns, for each request and after a restart.
- **Logs have a panel on the left**: save logs with their filter under a name, and find those of your requests in a group of their own.
- **A click on a log line** opens it in place, opens it in a popup or only selects text, as you choose above the lines.
- **Control characters in logs** show by name too. Copying a line copies the characters themselves.
- **Filter logs by a whole text**: spaces belong to it, so no quotes are needed. Press Enter after each to add another. Pasted control characters show by name there too.
- **Click a filter chip** to go to the next line with it, with Shift to the one before. That line and its column get a frame in the colour of the chip. Right click it to change it or pick its colour.
- **Saved logs are part of an export**, with their filters.
- **How fast logs come in** shows in the status bar, once it is more than a few lines a second.
- **Use the logs of another request**, filter included, without filling them in again.
- **Telnet messages in parts**: one with `ENQ`, `|` or the like between its parts gets a field for each. Paste a message and it falls apart by itself.
- **Telnet answers in colour**, with control characters shown by name, such as `ENQ` and `ETX`.
- **Drag the space** between log columns to make one wider.
- **A new version** is mentioned in the status bar. api-er asks GitHub once a day and sends nothing about you. Switch it off under Settings, Data.
- **Share one request** or folder: drag it out of the window to a folder, a mail or a chat, or right click it and choose Export. Drop such a file on a folder to put it there, or anywhere else to open it in a tab.
- **Share logs** the same way, with their filter: drag them out of the panel, or right click them for Export and Import.
- **An AWS MFA code lasts** its 12 hours, also when you close api-er. The session is encrypted on disk, and Settings, Secrets forgets it.
- **Logs say what they are doing** while they unlock, connect and search.
- **About** in the settings: the version, what is new and a check for updates.
- **Less memory**: about 98 MB with its window open, it was 116.
- Fixed: a busy log pushed the lines of a quiet one out of view, such as those a CloudWatch query found. Each log now has its share.
- Fixed: exports without secrets still had the sign-in details under Auth, and secret headers, fields and parts of addresses.
- Fixed: the ring around a telnet message was cut off at the top.

## 1.0.0

The first release. A native API client in Rust: one exe, no account, no browser inside.

- **Requests** over HTTP and telnet: params, auth, headers, body, notes, saved examples, copy as cURL or C#, paste cURL.
- **Scripts** before and after, with Postman's `pm.*`, moment and lodash.
- **Answers** as pretty, raw or hex, with headers, tests, a timing waterfall and a full log to copy.
- **Runner** for a folder: in order or in parallel, with CSV or JSON data, in the order you drag, with an optional warm-up request.
- **Load tests** with live charts of speed, errors and spread.
- **Logs** from files, folders and AWS CloudWatch, live or with Logs Insights, MFA included.
- **Postman** collections, environments and zips, in and out.
- **Tabs** to pin, group and split. Unsaved work is there again after a restart.
- **Suggestions** for variables, scripts and values sent before.
- **Secrets** are encrypted on disk with your Windows account, masked on screen and left out of exports.
- **Looks**: light or dark, frosted glass, accents and base colours, zoom, simple or power mode.

Good to know: the exe is not signed, so Windows may ask before it opens the first time. Files copied to another computer or account open without their secrets. OAuth 2 sign-in, client certificates and WebSocket are not there yet.
