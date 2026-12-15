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

## Skydive's speed test

OpenAI's Skydive post and launch stream (Dec 14, 2026) say Skydive clicks 17× faster than ChatGPT's computer use on its Default tier and 26× faster on Fastest. Skydive runs on GPT-6.1 Terra, and the baseline is that model with ChatGPT's turn-based computer use. A 62 s clip in the post shows the test: for 60 s a square appears in a random grid cell; the agent clicks it and the next one appears. `/aim` in [`workflows.py`](workflows.py) rebuilds it (12×12 grid); run it with [`aim.sh`](aim.sh). The page measures each reaction from the moment a target appears until it's clicked. In every agent run, the model chose each click from the state it had just read.

| Agent | Hits in 60 s | Avg reaction | Source |
| --- | ---: | ---: | --- |
| ChatGPT computer use, GPT-6.1 Terra | 12 | 4,656 ms | OpenAI's clip |
| Skydive, Default | 210 | 276 ms | OpenAI's clip |
| Skydive, Fastest | 322 | 178 ms | OpenAI's clip |
| Codex built-in computer use (Safari), GPT-6.1 Terra Fast | 10 (6–10) | 5,875 ms | this Mac, median of 3 |
| thunder-cu (Brave tab), GPT-6.1 Terra Fast, in Codex | 28 (14–47) | 2,124 ms | this Mac, median of 3 |
| thunder-cu (Brave tab), Claude Opus 5.5, in Claude Code | 37 (36–37) | 1,615 ms | this Mac, median of 3 |
| thunder-cu (Brave tab), Claude Haiku 5.5, in Claude Code | 51 (50–51) | 1,158 ms | this Mac, median of 3 |
| thunder-cu alone, scripted loop with no model | 712–1,057 | 57–84 ms | this Mac, 2 runs |

With the same model, thunder-cu is about 2.8× faster than the built-in computer use (comparing medians), and Claude Haiku 5.5 is 4× faster than OpenAI's own baseline. Skydive is 17–26× faster than that baseline because it streams video and audio into the model and acts while it thinks. A turn-based tool can't match that while the model takes about a second per turn. thunder-cu adds under 0.1 s per click; the rest of every turn is the model.

The built-in browser plugin needs the ChatGPT app's host, so in the Codex CLI the baseline used desktop computer use on Safari. The variance between Terra runs came from model latency: in 60 s, the agents made between 19 and 52 tool calls.

Skydive's other benchmark, OSWorld 2.1 (about 2 min per task, versus 11 min for Terra in ChatGPT), runs on Ubuntu VMs, so it can't be run with thunder-cu. If you have Skydive access, please run `/aim` with it and share your numbers.
