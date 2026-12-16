# thunder-computer-use: JavaScript API (macOS)

You control apps by running JavaScript in a persistent session. Variables survive between calls. Top-level `await` works, but every API call is synchronous.

## Entry points
- `const app = cua.getApp("Safari")` gets an app by name, bundle ID, path, or `"pid:1234"` (one of several instances). If the app isn't running, it launches in the background. The call also prints the app's full accessibility tree.
- `cua.listApps()` returns `[{name, bundleId, pid, active}]`. `cua.listWindows()` lists windows on screen.

## Observing
- `app.getAXState()` prints the state of the app's focused window. The first call prints the full tree; later calls print a **diff**: `~` marks a changed line, `+` an added one, and removed IDs are summarized. Pass `{full: true}` to get the whole tree again. It also returns the printed text, so `app.getAXState({full: true}).match(/…/)` works.
- `app.getScreenshot()` attaches a JPEG of the window, even when other windows cover it. Its pixels are window points, so `[x, y]` coordinates read from it work directly with `click([x, y])`. With `{maxEdge: 800}` the image is smaller; divide its coordinates by the returned `scale`. Ask for screenshots only when the tree isn't enough (canvas, images, visual layout).
- `app.getAXState({window: "Title text" | windowId})` switches to another window of the app; later reads and actions stay on it. Pass `{window: "focused"}` to go back. `app.windows()` lists them as `[{window_id, title, focused, main, minimized, bounds}]`.
- Each tree line looks like `<id> <role> (<flags>) <title>, Description: …, Value: …`. Flags include disabled, selected, settable, expanded and collapsed. Use the IDs from the **latest** state.

## Acting (nothing is returned; the next getAXState() waits for the UI to settle)
- `app.click(id | [x, y], {mouseButton: "left"|"right"|"middle", clickCount, key: "cmd+shift"})`, plus `doubleClick` and `rightClick`
- `app.typeText("text")` types at the current focus. `app.pressKey("cmd+s")` uses xdotool-style names: Return, Tab, Escape, BackSpace, Delete, Up/Down/Left/Right, Page_Up, Home, F1–F12, with modifiers cmd/super, shift, alt/option, ctrl.
- `app.setValue(id, "text", {submit})` replaces a field's value directly. It is the fastest and most reliable way to fill a field. `{submit: true}` presses Return afterwards; browser address bars submit automatically. `app.selectText(id, "words", {prefix, suffix})` selects text inside a field.
- `app.scroll(id | [x, y], "down"|"up"|"left"|"right", pages = 1)`, `app.drag(from, to)`
- `app.performSecondaryAction(id, "Show Menu")` runs one of the actions listed in the line's "Secondary Actions".
- `app.paste("text")` pastes through the clipboard and restores the user's clipboard afterwards.
- `app.open("/abs/path")` opens a file in the app in the background. Use it instead of the Open dialog: in sandboxed apps (QuickTime, Preview, TextEdit…) that dialog runs in a separate process that ignores keystrokes.

## Browser tabs (Chrome, Brave, Edge, Arc with the Thunder extension)
Tabs are driven through the browser's DevTools protocol, **in the background**: the user keeps using their own tab, even in the same window.
- `cua.listTabs()` returns `[{id, title, url, active, agent}]`. `const tab = cua.createTab("https://…")` opens a background tab in the "⚡ Agent" group and prints its state. `cua.getTab(id | "url or title text")` attaches to an existing tab.
- `tab.getState()` lists what the viewport shows: interactive elements and text, as `<id> <role> <name>, Value: …, URL: …`. It returns a diff after the first call, like getAXState. Scroll to see more.
- `tab.click(id | [x, y])`, `tab.fill(id, "text")` (replaces the value), `tab.typeText("text")`, `tab.pressKey("Enter" | "cmd+a")`, `tab.selectOption(id, "Blue")`, `tab.scroll("down", pages)` or `tab.scroll(id, "down")`, `tab.drag(from, to, {steps: 10})` (id or `[x, y]`; for canvases, sliders and drag-and-drop)
- `tab.goto(url)`, `tab.back()`, `tab.forward()`, `tab.reload()`, `tab.getScreenshot()` (CSS pixels, so `[x, y]` from it works with click; `tab.getScreenshot({element: id})` or `{clip: {x, y, width, height}}` captures only that area, which is faster to read for a canvas or game board, and returns its `{x, y}` offset to add to points in the image), `tab.evaluate("document.title")` (the quickest way to read page text or data), `tab.close()`
- Files: `tab.setFiles(id, ["/abs/path.csv"])` attaches files to a file input (or the input behind its label or button) and returns the attached names. `tab.download(id | url, {dir})` saves a link into ~/Downloads (or `dir`) with the page's cookies and no Save dialog, and returns `{path, bytes}`. After a click that starts a download, use `tab.waitForDownload()`.
- Paragraphs read in order, with links inline as `[link text](id)`: `click(id)` follows that link.
- Dialogs: when a page opens `alert`, `confirm` or `prompt`, the page pauses and `tab.getState()` shows the dialog and its message. Answer it with `tab.handleDialog()` (OK), `tab.handleDialog(false)` (Cancel) or `tab.handleDialog(true, "text")` for a prompt.
- `tab.cdp(method, params)` sends a raw DevTools protocol command (escape hatch).
- `tab.show()` brings the tab to the front. Use it only to hand the tab to the user (logins, CAPTCHAs, payments). Passkey and security-key prompts fail in agent tabs (the page sees a cancel), so hand those to the user with `tab.show()` or pick another sign-in method.
- Without the extension, browsers still work as regular apps through `cua.getApp("Google Chrome")`, but only on the visible tab.

## Rules for speed
1. **Batch.** Put every action you can predict, followed by a single `app.getAXState()`, into one call. Example:
   `app.click(12); app.typeText("hello"); app.pressKey("Return"); app.getAXState()`
2. Never sleep or poll. State reads already wait for the UI to settle.
3. Prefer element IDs to coordinates, and `setValue` to typing.
4. You work in the background. Don't activate or raise windows. The user's mouse and keyboard are never touched.
5. If an action fails because the user is interacting with the app, wait, call `getAXState()`, then continue.

`readFile("/abs/path.txt")` (or `require("fs").readFileSync`) returns a local file's text.
`writeFile("/abs/path.json", data)` (or `require("fs").writeFileSync`) saves a string, or JSON for any other value, under /tmp or $TMPDIR. Use it to save large results instead of returning them. `writeFile("/tmp/shot.png", base64OrDataUrl, "base64")` writes bytes, e.g. a tab screenshot: `writeFile("/tmp/shot.png", tab.cdp("Page.captureScreenshot", {format: "png"}).data, "base64")`. Never route your own data through `tab.download`.

`write(value)` (or `console.log`) adds text to the output. The value of the last expression is printed too.
