#!/usr/bin/env python3
"""Latency/size benchmark for computer-use MCP servers.

Runs `get_app_state` (no screenshot) repeatedly against the same apps through
each server's stdio MCP interface, keeping the server warm, and reports median
and p90 latency plus output size (chars/4 ~ tokens).

Usage:
  python3 scripts/bench.py --app Finder --app TextEdit \
      --server "thunder=target/release/thunder-cu mcp" \
      --server "ocu=open-computer-use mcp"
"""
import argparse, json, shlex, statistics, subprocess, time


class Server:
    def __init__(self, cmd):
        self.p = subprocess.Popen(shlex.split(cmd), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
        self.id = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "0"}})
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        self.tools = {t["name"]: t for t in self.rpc("tools/list")["result"]["tools"]}

    def rpc(self, method, params=None):
        self.id += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params or {}}) + "\n")
        self.p.stdin.flush()
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError("server exited")
            msg = json.loads(line)
            if msg.get("id") == self.id:
                return msg

    def state(self, app):
        args = {"app": app}
        props = self.tools["get_app_state"]["inputSchema"].get("properties", {})
        if "include_screenshot" in props:
            args["include_screenshot"] = False
        t = time.perf_counter()
        r = self.rpc("tools/call", {"name": "get_app_state", "arguments": args})["result"]
        ms = (time.perf_counter() - t) * 1000
        text = "".join(c.get("text", "") for c in r.get("content", []))
        return ms, len(text), r.get("isError", False)

    def close(self):
        self.p.stdin.close()
        try:
            self.p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.p.kill()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--server", action="append", required=True, help="name=command")
    ap.add_argument("--app", action="append", required=True)
    ap.add_argument("-n", type=int, default=10)
    a = ap.parse_args()
    rows = []
    for spec in a.server:
        name, cmd = spec.split("=", 1)
        s = Server(cmd)
        for app in a.app:
            s.state(app)  # warm up: session start, permissions, first AX contact
            times, sizes, errs = [], [], 0
            for _ in range(a.n):
                ms, size, err = s.state(app)
                times.append(ms)
                sizes.append(size)
                errs += err
            times.sort()
            rows.append((name, app, statistics.median(times), times[int(len(times) * 0.9) - 1], statistics.median(sizes) / 4, errs))
        s.close()
    print(f"{'server':10} {'app':18} {'p50 ms':>8} {'p90 ms':>8} {'~tokens':>8} {'errors':>6}")
    for r in rows:
        print(f"{r[0]:10} {r[1]:18} {r[2]:8.0f} {r[3]:8.0f} {r[4]:8.0f} {r[5]:6}")


if __name__ == "__main__":
    main()
