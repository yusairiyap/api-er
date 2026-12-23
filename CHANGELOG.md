# Changelog

Versions are `major.minor.patch`: patch for fixes, minor for new things, major when saved files or exports stop working with older versions.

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
