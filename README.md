<p align="center"><img src="assets/banner.png" alt="thunder: computer use" width="100%"></p>

# thunder-computer-use

[![CI](https://github.com/nagiflow/thunder-computer-use/actions/workflows/ci.yml/badge.svg)](https://github.com/nagiflow/thunder-computer-use/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platform: macOS](https://img.shields.io/badge/platform-macOS-lightgrey.svg?logo=apple)](#install)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg?logo=rust)](https://www.rust-lang.org)
[![MCP server](https://img.shields.io/badge/MCP-server-8A2BE2.svg)](https://modelcontextprotocol.io)
[![GitHub stars](https://img.shields.io/github/stars/nagiflow/thunder-computer-use?style=social)](https://github.com/nagiflow/thunder-computer-use/stargazers)

**Computer use for AI agents that runs 8× faster than ChatGPT's built-in one (up to 42× on file transfers), without ever touching your mouse, keyboard or focus.**

thunder-cu is an MCP server written in Rust. It drives macOS apps and browser tabs in the background, so you can keep working in the same app, or the same browser window, while the agent works next to you. It's a drop-in replacement for Codex computer use and works with Claude Code, Codex CLI, Cursor, Claude Desktop and any other MCP client.

```
const app = cua.getApp("TextEdit")             // launches in the background, prints the UI tree
app.click(12); app.typeText("Hello"); app.pressKey("cmd+s"); app.getAXState()   // one LLM turn
```

**Against ChatGPT/Codex's built-in Computer plugin**, on its own Brave fixtures, on the same Mac ([details](benchmarks/README.md)):

| Task | Built-in Computer | thunder-cu | |
|---|---:|---:|---:|
| Support-ticket workflow (8 actions, 3 reads) | 1,431 ms | **179 ms** | 8.0× |
| Upload a 1 MB file | 638 ms | **65 ms** | 9.8× |
| Download a 1 MB file | 1,262 ms | **30 ms** | 42× |
| Live Wikipedia search (network-bound) | 904 ms | **739 ms** | 1.2× |
| Article snapshot size | 230K chars | **6.2K chars** | 97% less |

On [Skydive's click-the-target speed test](benchmarks/README.md#skydives-speed-test), with the model picking every click, thunder-cu clicks about 3× faster than the built-in computer use with the same model (GPT-6.1 Terra). That's still well behind Skydive, which streams the screen into the model.

## Why it's fast

What makes a computer-use loop slow isn't clicking. It's **LLM round trips** and **bloated state**. thunder-cu fixes both:

| | Typical computer-use MCP | thunder-cu |
|---|---|---|
| Actions per LLM turn | 1 (every action is followed by another "get state" call) | **many**: a `js` tool runs a whole batch, then one state read |
| Waiting for the UI | fixed sleeps, or none | **event-driven settle**: waits for accessibility notifications to go quiet (0.1 s native, 0.25 s web), only before the next read |
| State after an action | full tree and/or a screenshot | **diff** (`~` changed, `+` added, removed ID ranges) |
| Offscreen content | serialized anyway | culled (scrolled-away rows, 1-pt WebKit slivers, clipped scroll areas) |
| Screenshots | every step | only on request, as a JPEG at point resolution |

### Measured

`get_app_state` (no screenshot), warm server, median of 8 calls, M-series Mac, macOS 27. Reproduce with `scripts/bench.py`.

| App | thunder-cu p50 | open-computer-use p50 | thunder-cu tokens | open-computer-use tokens |
|---|---:|---:|---:|---:|
| ChatGPT (WebKit) | **37 ms** | 524 ms | **1.9K** | 9.8K |
| Google Chrome (page) | **5 ms** | 45 ms | **0.4K** | 0.6K |
| TextEdit | **7 ms** | 43 ms | **0.6K** | 0.8K |
| Finder | **2 ms** | 3,519 ms | **0.1K** | 19.9K |

End to end, eight browser-tab actions plus three settled state reads take about **0.18 s**. One click in a background native app takes about 90 ms. A typing + submit + read batch in a background Chrome window takes about 0.6 s.

**With a real agent** (Claude Code, only thunder-cu available; reproduce with `scripts/agent_eval.sh`):

| Task | Tool calls | Wall time | Notes |
|---|---:|---:|---|
| TextEdit: new doc, type a haiku, bold line 1, report the text, close without saving | 6 | 24 s | typing, selecting and bolding batched into one call |
| Background Chrome tab: open Wikipedia, search, read the first sentence, close the tab | 5 | 22 s | the user's own tab stays in front the whole time |

Most of the wall time is model thinking. The tool calls themselves total about 1–2 s.

## What it can do

- **Native apps in the background.** Events go straight to the target process, which is made to *believe* it is active without becoming frontmost. Your pointer never moves, your frontmost app stays frontmost, and focus theft is reverted. It works with AppKit, SwiftUI, Catalyst, Chromium and Electron apps.
- **Browser tabs in the background.** With the Thunder extension (Chrome, Brave, Edge, Arc, Vivaldi), the agent drives **any tab, including a background tab in the window you're using**, over the DevTools protocol with focus emulation. Agent tabs open muted and inactive, in an "⚡ Agent" tab group.
- **Agent cursor.** A click-through overlay cursor glides to each target, ordered just above the target window. It fades out about 1.2 s after the agent's last action.
- **You stay in control.** If you're using the app the agent targets, its actions are refused until you've been idle for 5 s. Then the agent must re-read the state before acting again. Terminal apps are blocked by default.
- **Fast state.** Accessibility tree with stable element IDs across reads, text diffs, compact lines in the familiar `<id> <role> (<flags>) <title>, Value: …` format.
- **Codex-compatible classic tools** (`get_app_state`, `click`, `type_text`, `press_key`, `set_value`, `scroll`, `drag`, `select_text`, `perform_secondary_action`, `list_apps`, `list_windows`). Every action **returns the updated state diff**, so even one-action-per-turn agents skip the extra `get_app_state` round trip.

## Install

Needs macOS 14 or later, on Apple silicon or Intel.

```sh
curl -fsSL https://raw.githubusercontent.com/nagiflow/thunder-computer-use/main/install.sh | sh
```

Or build from source (Rust 1.88+):

```sh
cargo install --git https://github.com/nagiflow/thunder-computer-use
```

### Permissions

macOS ties permissions to the app that **launches** thunder-cu: your terminal for Claude Code or Codex CLI, or the Claude/Cursor app for desktop clients.

- **Accessibility** (required): System Settings > Privacy & Security > Accessibility
- **Screen Recording** (only for screenshots): System Settings > Privacy & Security > Screen Recording

Run `thunder-cu doctor` to check both.

### Add it to your agent

**Claude Code**
```sh
claude mcp add thunder -- thunder-cu mcp
```

**Codex CLI** (`~/.codex/config.toml`)
```toml
[mcp_servers.thunder]
command = "thunder-cu"
args = ["mcp"]
```

**Cursor / Claude Desktop / others** (`mcpServers` JSON)
```json
{ "mcpServers": { "thunder": { "command": "thunder-cu", "args": ["mcp"] } } }
```

### Background browser tabs (optional)

```sh
thunder-cu install-browser          # registers the native messaging bridge
```

Then open `chrome://extensions`, turn on **Developer mode**, click **Load unpacked**, and choose the `extension` folder. `install.sh` puts it in `~/.local/share/thunder-cu/extension`. Restart the browser once.

While the agent drives a tab, Chrome shows its standard "started debugging this browser" bar. The extension detaches after 60 s idle, or when no agent is connected.

## Using it

The `js` tool is the fast path. The first call returns the full API reference (it's also in [`src/docs.md`](src/docs.md)).

```js
// Native app
const notes = cua.getApp("Notes");
notes.click(31); notes.typeText("Groceries\nmilk\neggs"); notes.getAXState();

// Browser tab, in the background
const tab = cua.createTab("https://en.wikipedia.org");
tab.fill(4, "Rust programming language"); tab.pressKey("Enter"); tab.getState();
```

| Native app | Browser tab |
|---|---|
| `getAXState({full})`, `getScreenshot()` | `getState({full})`, `getScreenshot()` |
| `click(id \| [x,y], {mouseButton, clickCount, key})` | `click(id \| [x,y])` |
| `typeText`, `pressKey("cmd+shift+t")`, `paste` | `typeText`, `pressKey("Enter")` |
| `setValue(id, v, {submit})`, `selectText(id, text)` | `fill(id, v)`, `selectOption(id, text)` |
| `scroll(target, dir, pages)`, `drag(from, to)` | `scroll(dir, pages)`, `goto`, `back`, `evaluate` |
| | `setFiles(id, paths)`, `download(id \| url)`, `waitForDownload()` |
| `performSecondaryAction(id, "Show Menu")` | `show()` (hand the tab to the user) |

### Configuration

| Variable | Effect |
|---|---|
| `THUNDER_NO_CURSOR=1` | don't show the agent cursor |
| `THUNDER_ALLOW_TERMINALS=1` | allow driving terminal apps (blocked by default) |
| `THUNDER_DENY_APPS=1Password,com.apple.MobileSMS` | never drive these apps (names or bundle IDs) |
| `THUNDER_WRITE_DIRS=/Users/me/Exports:/Volumes/Data/out` | extra folders `writeFile` may write to (only `/tmp` and `$TMPDIR` by default) |
| `THUNDER_BROWSER=brave` | which browser bridge to use when several are running |
| `THUNDER_BROWSER_SOCKET=…/browser-123.sock` | pin one bridge exactly (several profiles of one browser) |
| `THUNDER_QUIET_MS=40` | DOM quiet time that counts as settled in browser tabs |
| `THUNDER_ONE_CALL=1` | read trees with one `AXUIElementCopyHierarchy` call (faster only for huge, fully visible trees) |
| `THUNDER_DEBUG=1` | timing breakdown on stderr |

## How it works

```
MCP client ──stdio──▶ thunder-cu mcp
                        ├─ js tool: QuickJS session with the `cua` API (many actions per call)
                        ├─ AX tree: culled walk → prune/flatten → stable IDs → text diff
                        ├─ settle: AXObserver notifications, quiet-window wait before reads
                        ├─ input: CGEventPostToPid / SLEventPostToPid with window routing fields,
                        │         synthetic app activation (no real focus change), focus-steal guard
                        ├─ cursor: click-through NSWindow above the target window
                        └─ browser: unix socket ─▶ thunder-cu (native messaging host) ─▶ extension
                                                     └─ chrome.debugger CDP on background tabs
```

A few design notes:
- Prefer accessibility actions (`AXPress`, `AXValue`) when they are the faithful equivalent of the input. They need no focus at all.
- A background window swallows its first click, so a click is preceded by a priming click outside the content, while the app is synthetically active.
- Keyboard input runs with the target window made key, so menu key equivalents validate. Cmd-shortcuts press the matching menu item directly when it's enabled.
- Private SkyLight calls are resolved at runtime. If one is missing on some macOS version, the matching feature degrades instead of crashing. Run `thunder-cu doctor` to see which are available.

## Troubleshooting

- **`thunder-cu doctor` reports a missing permission.** Grant it to the app that launches thunder-cu (terminal or MCP client), then restart that app.
- **The browser bridge never connects.** Keep the binary on your internal disk (`~/.local/bin`, which `install.sh` uses). A browser that starts a host from an external volume can block on a macOS file-access prompt. Run `thunder-cu install-browser` again after moving the binary.
- **Actions fail with "The user is still interacting".** This is intended: the app is frontmost and you used it within the last 5 s.

## Limitations

- macOS only for now. The core (tree, diff, REPL, MCP, browser bridge) is platform-neutral; Windows (UI Automation) and Linux (AT-SPI) backends are planned.
- Drag sessions that the window server owns (moving windows, Finder drag-and-drop) need the real pointer, so they are not supported.
- Canvas-only UIs (games, some design tools) expose no accessibility tree. Use `getScreenshot()` and coordinates.
- Background typing into Chromium apps without the extension goes to their key window, which is the window the user last focused in that app.

## Acknowledgements

The background-input techniques build on public work by [yabai](https://github.com/koekeishiya/yabai) (window-server event records), [open-computer-use](https://github.com/iFurySt/open-computer-use) and [cua](https://github.com/trycua/cua). The `AXUIElementCopyHierarchy` signature comes from the open-source [hench](https://github.com/shhivv/hench) notes.

## License

MIT
