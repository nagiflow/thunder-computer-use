# Contributing

```sh
cargo build && cargo test
node --test tests/*.test.mjs                           # extension unit tests
cargo clippy --all-targets && cargo fmt --check
python3 scripts/mcp_smoke.py target/debug/thunder-cu   # live end-to-end test (drives TextEdit)
python3 scripts/bench.py --app Finder --server "thunder=target/release/thunder-cu mcp"
```

- The live tests need Accessibility permission for your terminal.
- `thunder-cu run '<js>'` runs one snippet against the API. It's the quickest way to try a change.
- `THUNDER_DEBUG=1` prints per-phase timings (capture, prune, settle, menu bar).
- Speed is a feature. Include before/after numbers from `scripts/bench.py` with any change to capture, settle or input.

Layout:

- `src/tree.rs`: platform-neutral tree, pruning, stable IDs, diffs (unit tested)
- `src/mac/`: Accessibility reads, input, settle, cursor, capture, apps
- `src/browser/`: native messaging host, CDP client, injected page helper
- `src/repl.rs`, `src/prelude.js`, `src/docs.md`: the `js` tool and its docs
- `src/mcp.rs`: the MCP server and the classic tools
- `extension/`: the Chrome extension, a thin CDP relay

New platform backends (Windows UI Automation, Linux AT-SPI) go next to `src/mac/` and reuse `tree.rs`, `repl.rs` and `mcp.rs`.

## Releasing

Releases are built on a Mac, not in CI (GitHub's macOS runners are too costly for this project). CI only runs cheap Linux checks.

```sh
# bump version in Cargo.toml and extension/manifest.json, add a CHANGELOG entry, commit
scripts/release.sh            # fmt, clippy, tests, universal build, packaging into dist/
scripts/release.sh --publish  # same, then tag vX.Y.Z and upload the assets with gh
```
