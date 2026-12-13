# Benchmarks: thunder-cu vs the built-in Computer plugin

Brave 158 on an Apple M4 running macOS 27.2.1, December 2026. Both plugins ran in Codex against the same loopback fixtures, from [`workflows.py`](workflows.py). Times are medians of successful runs, measured inside each plugin's JS session from the first input to the snapshot that shows the result. They exclude model time. The fixture server verified every run: the saved ticket JSON, and the SHA-256 of uploaded and downloaded files.

| Task | Built-in Computer | thunder-cu 0.1 | **thunder-cu 0.2** |
| --- | ---: | ---: | ---: |
| Route a support ticket: 8 actions, 3 reads | 1,431 ms (5/5) | 1,178 ms (5/5) | **179 ms** (5/5) |
| Upload a 1 MB CSV from a background tab | 638 ms (3/3) | no file attached | **65 ms** (5/5) |
| Download a 1 MB CSV | 1,262 ms (2/5) | 1,103 ms (6/9) | **30 ms** (5/5) |
| Live English Wikipedia search, 6 queries | 904 ms | 1,030 ms | **739 ms** (6/6) |
| Article snapshot, median | 230,362 chars | 8,339 chars | **6,239 chars** |

The two snapshot sizes cover different scopes: Computer returns the full DOM, thunder-cu the viewport. Search time is mostly Wikipedia's response and page load.

## What made 0.2 faster

- **Settle in one round trip.** The page helper tracks in-flight fetch and XHR requests, real navigations (the Navigation API), short timers started by the agent's input, and the time since the last DOM change. A state read returns as soon as these are quiet for 40 ms (`THUNDER_QUIET_MS`), and the same call returns the snapshot. In 0.1, every read after a click waited at least 350 ms plus 200 ms of quiet; that was about 90% of the ticket time.
- **Batched input.** A click's mouse events, or a key's down and up, go to the extension as one message.
- **Uploads.** `tab.setFiles(id, paths)` sets the files with `DOM.setFileInputFiles`. Hidden file inputs stay in the snapshot.
- **Downloads.** `tab.download(id | url)` fetches inside the page with its cookies and writes to `~/Downloads`, with no Save panel. If the page can't read the file, the browser's download manager takes over and its Save panel is confirmed through Accessibility.
- **Reading order.** Paragraphs are one line with links inline as `[text](id)`, without footnote markers, so sentences no longer split around links.

## Reproduce

1. `python3 benchmarks/workflows.py` prints a loopback URL, the upload file path and its hash.
2. `benchmarks/thunder/run.sh "<that first output line>" [thunder-cu] [runs]` runs the ticket, upload, download and search tasks through thunder-cu ([drivers](thunder/)). If several browser profiles have the extension, set `THUNDER_BROWSER_SOCKET` to pick one.
3. For the built-in plugin, run the same steps in its JS session with Playwright locators. Load a fresh fixture page per trial (replace `RUN` with a unique ID). Leave the browser idle during native actions, and keep download settings the same for both plugins.

Stop the server with Ctrl-C; this deletes the temporary upload file. Remove only the downloads whose names contain the run's token and whose hash matches the printed digest.
