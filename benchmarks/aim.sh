#!/bin/sh
# Skydive's speed test: for 60 s a target appears in a random cell of a grid; the agent clicks
# it and the next one appears. Scores hits and average reaction (target shown -> clicked).
# OpenAI's baseline is ChatGPT's computer use on GPT-6.1 Terra, the model Skydive runs on.
# 1. python3 benchmarks/workflows.py > srv.log      (prints the URL; logs one JSON line per run)
# 2. benchmarks/aim.sh "<URL from srv.log>" <config> <run-id>
#    config: codex-builtin | codex-thunder | claude-thunder (MODEL=...) | script (no model)
# 3. grep '"aim"' srv.log  -> hits and avg_ms per run, as measured by the page.
set -eu
URL=$(echo "$1" | awk "{print \$1}" | sed "s|/RUN/|/$3/|")aim; CFG="$2"
TASK="Open $URL in a new browser tab and click Start. For 60 seconds a blue square labeled Target appears in a grid; click it as fast as you can, and a new one appears somewhere else. Click every target yourself, one target per action, from the state you see; don't write a loop or script that finds and clicks targets for you. When the page says Time's up, reply with that line."
set -- -m gpt-6.1-terra -c 'service_tier="priority"' -c 'model_reasoning_effort="low"' --skip-git-repo-check
case "$CFG" in
  codex-builtin)
    # The browser plugin needs the ChatGPT app's host, so the CLI drives Safari with desktop computer use.
    codex exec "$@" "Using the built-in Computer Use desktop tools (not the browser plugin), in Safari: $TASK" ;;
  codex-thunder)
    codex exec "$@" -c mcp_servers.computer-use.enabled=false -c mcp_servers.node_repl.enabled=false \
      -c 'plugins."computer-use@openai-bundled".enabled=false' -c 'plugins."browser@openai-bundled".enabled=false' \
      -c 'plugins."chrome@openai-bundled".enabled=false' -c 'plugins."unified-computer-use@openai-bundled".enabled=false' \
      -c 'mcp_servers.thunder.command="thunder-cu"' -c 'mcp_servers.thunder.args=["mcp"]' \
      "Using the thunder MCP js tool with a background browser tab: $TASK" ;;
  claude-thunder)
    D="${TMPDIR:-/tmp}/thunder-aim"; mkdir -p "$D"
    printf '{"mcpServers":{"thunder":{"command":"thunder-cu","args":["mcp"]}}}' > "$D/mcp.json"
    claude -p "Using the thunder js tool with a background browser tab: $TASK" --model "${MODEL:-claude-opus-5-5}" \
      --mcp-config "$D/mcp.json" --strict-mcp-config --allowedTools "mcp__thunder__js,mcp__thunder__js_reset" ;;
  script)  # thunder-cu alone: a loop finds and clicks each target, no model in the loop
    thunder-cu run "const tab = cua.createTab('$URL', {emit:false});
      let st = tab.getState({emit:false, full:true}); tab.click(Number(st.match(/(\\d+) button Start/)[1]));
      const end = Date.now() + 61000;
      while (Date.now() < end) { st = tab.getState({emit:false, full:true});
        const m = st.match(/(\\d+) button Target/); if (!m) break; tab.click(Number(m[1])); }
      tab.close(); 'done'" ;;
  *) echo "unknown config $CFG" >&2; exit 2 ;;
esac
