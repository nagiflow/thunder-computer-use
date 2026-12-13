#!/bin/sh
# Real-agent evaluation: runs tasks through Claude Code with only thunder-cu
# available, then reports tool calls, errors, wall time and cost per task.
# Usage: scripts/agent_eval.sh [path/to/thunder-cu]
set -eu
EXE="$(cd "$(dirname "${1:-target/release/thunder-cu}")" && pwd)/$(basename "${1:-target/release/thunder-cu}")"
OUT="${TMPDIR:-/tmp}/thunder-eval"
mkdir -p "$OUT"
printf '{"mcpServers":{"thunder":{"command":"%s","args":["mcp"]}}}' "$EXE" > "$OUT/mcp.json"

run() {
  name="$1"; shift
  claude -p "$*" --mcp-config "$OUT/mcp.json" --strict-mcp-config \
    --allowedTools "mcp__thunder__js,mcp__thunder__js_reset" \
    --output-format stream-json --verbose > "$OUT/$name.jsonl" 2>/dev/null || true
  python3 - "$OUT/$name.jsonl" "$name" <<'PY'
import json, sys
calls = errs = 0; res = {}
for line in open(sys.argv[1]):
    try: o = json.loads(line)
    except Exception: continue
    for c in (o.get("message") or {}).get("content", []) if isinstance(o.get("message"), dict) else []:
        if c.get("type") == "tool_use" and c.get("name", "").startswith("mcp__thunder"): calls += 1
        if c.get("type") == "tool_result" and c.get("is_error"): errs += 1
    if o.get("type") == "result": res = o
print(f"{sys.argv[2]:12} tool_calls={calls} errors={errs} turns={res.get('num_turns')} secs={res.get('duration_ms', 0)/1000:.1f} cost=${res.get('total_cost_usd', 0):.3f}")
PY
}

run textedit "Using the thunder computer-use tools: open TextEdit, create a new document, type a three-line haiku about thunder, make the first line bold, then report the exact text in the document. Do not save it: close the document and choose Delete in the save dialog."
run browser "Using the thunder computer-use browser tabs (not native app control): open a new background tab with https://en.wikipedia.org, search for 'Model Context Protocol', open the article, report its first sentence, then close the tab."
