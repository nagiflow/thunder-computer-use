#!/usr/bin/env python3
"""End-to-end MCP smoke test: drives a TextEdit document in the background.

Usage: python3 scripts/mcp_smoke.py [path/to/thunder-cu]
Requires Accessibility permission for the terminal running it.
"""
import json, subprocess, sys, time

exe = sys.argv[1] if len(sys.argv) > 1 else "target/debug/thunder-cu"
p = subprocess.Popen([exe, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
_id = 0

def rpc(method, params=None):
    global _id
    _id += 1
    p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": _id, "method": method, "params": params or {}}) + "\n")
    p.stdin.flush()
    while True:
        msg = json.loads(p.stdout.readline())
        if msg.get("id") == _id:
            return msg

def call(name, args):
    t = time.time()
    r = rpc("tools/call", {"name": name, "arguments": args})["result"]
    ms = (time.time() - t) * 1000
    text = "\n".join(c.get("text", f"[{c['type']}]") for c in r["content"])
    return r, text, ms

init = rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "0"}})
assert init["result"]["serverInfo"]["name"] == "thunder-computer-use", init
p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
tools = [t["name"] for t in rpc("tools/list")["result"]["tools"]]
assert "js" in tools and "click" in tools, tools
assert rpc("ping")["result"] == {}

# Code mode: open a document, fill it, verify, all in two calls.
r, text, ms = call("js", {"code": 'const t = cua.getApp("TextEdit", {emit:false}); t.pressKey("cmd+n"); t.getAXState({emit:false}).length > 0'})
assert not r["isError"], text
print(f"js open doc: {ms:.0f} ms")
r, text, ms = call("js", {"code": 'const st = t.getAXState({emit:false, full:true}); const id = Number(st.match(/(\\d+) text entry area/)[1]); t.setValue(id, "smoke test"); t.selectText(id, "test"); t.typeText("ok"); t.getAXState()'})
assert not r["isError"] and "smoke ok" in text, text
print(f"js batch (setValue+selectText+typeText+state): {ms:.0f} ms")

# Classic tools return the post-action diff.
r, text, ms = call("get_app_state", {"app": "TextEdit"})
assert "text entry area" in text, text
idx = text.split(" text entry area")[0].split()[-1]
r, text, ms = call("set_value", {"app": "TextEdit", "element_index": idx, "value": "classic"})
assert "classic" in text, text
print(f"classic set_value (+diff): {ms:.0f} ms")
r, text, ms = call("press_key", {"app": "TextEdit", "key": "cmd+a"})
assert not r["isError"], text

# Errors are tool errors, not protocol errors.
r, text, ms = call("js", {"code": "throw new Error('boom')"})
assert r["isError"] and "boom" in text
r, text, ms = call("click", {"app": "TextEdit", "element_index": "99999"})
assert r["isError"] and "Unknown element" in text, text

# Cancellation interrupts a runaway script.
import threading
_id += 1
cid = _id
p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": cid, "method": "tools/call", "params": {"name": "js", "arguments": {"code": "while (true) {}"}}}) + "\n")
p.stdin.flush()
time.sleep(0.5)
p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": cid}}) + "\n")
p.stdin.flush()
while True:
    msg = json.loads(p.stdout.readline())
    if msg.get("id") == cid:
        break
assert msg["result"]["isError"] and "cancelled" in msg["result"]["content"][-1]["text"], msg
r, text, ms = call("js", {"code": "1 + 1"})
assert text.strip().endswith("2"), text
print("cancellation ok")

# Clean up: close the document without saving.
call("js", {"code": 't.pressKey("cmd+w"); const s = t.getAXState({emit:false, full:true}); const d = s.match(/(\\d+) button Delete/); if (d) t.click(Number(d[1])); 0'})
r, text, ms = call("js", {"code": 't.getAXState({emit:false}); t.windows().length'})
print("windows left:", text.strip().splitlines()[-1])
p.stdin.close()
p.wait(timeout=5)
print("MCP smoke test passed")
