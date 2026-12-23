# Changelog

## 0.3.0

Fixes for gaps found while replaying OpenAI's Skydive demos.

- The browser bridge accepts the Chrome Web Store build of the extension. Run `thunder-cu install-browser` again after updating.
- The extension no longer asks for access to all sites; it never needed it.
- `app.open(path)` opens a file in a native app in the background, without the Open dialog. Sandboxed apps (QuickTime, Preview, TextEdit) run that dialog in another process, which ignores background keystrokes.
- `tab.drag(from, to, {steps})` drags in a browser tab with pointer events, so agents can draw in canvas apps like Excalidraw.
- `tab.getScreenshot({element: id})` and `tab.getScreenshot({clip: {x, y, width, height}})` capture only part of the page and return its offset. This makes screenshots of canvas games and boards smaller and faster to read.
- `writeFile(path, data)` (and `require("fs").writeFileSync`) saves text, or JSON for other values. It writes only under `/tmp` and `$TMPDIR` unless `THUNDER_WRITE_DIRS` adds folders. Other `fs` methods now fail with "fs.X is not available" instead of "not a function".
- The "user is still interacting" guard no longer counts thunder's own key presses as user input. They reset the system idle time, so after a key press to the frontmost app, the next action was refused for 5 s.

## 0.2.0

Faster browser tabs, file uploads and downloads. Measured against Codex's built-in Computer plugin on its own fixtures, see benchmarks/README.md.

- Browser settle in one round trip: the page reports in-flight requests, navigations, armed short timers and DOM quiet time; the state read returns the snapshot in the same call. The ticket workflow dropped from 1,178 ms to 179 ms.
- A click's or a key's CDP events go to the extension as one batch.
- `tab.setFiles(id, paths)`: attach files to file inputs, including hidden ones.
- `tab.download(id | url)`: in-page download with the page's cookies, written to ~/Downloads with no Save dialog; falls back to the download manager and confirms the browser's Save panel through Accessibility. `tab.waitForDownload()` handles downloads that start from a click.
- Reading-order text: paragraphs with inline `[link](id)` references; footnote markers dropped.
- `tab.cdp(method, params)` escape hatch; `cua.getApp("pid:N")`; `THUNDER_BROWSER_SOCKET`, `THUNDER_QUIET_MS`.
- Save-panel confirmation for native apps (`save-panel` / `OKButton` identifiers).
- New identity: the bolt cursor (an arrow pointer with a lightning tail and cyan/ultraviolet motion echoes). The agent cursor on screen and in pages now uses it, and the extension has new 16/32/48/128 icons. Sources are in `assets/` (`assets/render.sh` regenerates the PNGs).
- The extension needs the `downloads` permission: reload it after updating.

## 0.1.0

First release (macOS).

- `js` code-mode tool: a persistent QuickJS session with the `cua` API, so one LLM turn runs many actions.
- Codex-compatible classic tools. Each action returns the updated state diff.
- Accessibility state: offscreen culling, prune/flatten pipeline, stable element IDs, text diffs.
- Event-driven settle on accessibility notifications.
- Background input for AppKit, SwiftUI, Catalyst, Chromium and Electron apps: process-targeted events, synthetic activation, focus-steal guard.
- Background browser tabs through the Thunder extension and a native messaging bridge (CDP with focus emulation).
- Agent cursor overlay.
- Single-window JPEG screenshots via ScreenCaptureKit.
- Safety: user-activity guard, terminal apps blocked by default, configurable deny list.
