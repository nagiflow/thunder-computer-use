"""Serve disposable, loopback-only computer-use tasks. Run with Python 3.10+."""
import hashlib
import json
import re
import secrets
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

DATA = b"ticket,account,total\n" + b"4281,Northwind,205.20\n" * 48000
DIGEST = hashlib.sha256(DATA).hexdigest()
EXPECTED = {"ticket": "4281", "team": "Billing", "priority": "High",
            "note": "Duplicate charge on INV-205", "follow": True}

PAGE = """<!doctype html><meta charset=utf-8><title>Support desk benchmark</title>
<style>body{font:16px system-ui;margin:3em auto;max-width:680px}
input,button,select{padding:6px;margin:6px;font:inherit} output{display:block;color:teal}</style>
<h1>Support desk</h1>
<a href="export" download>Download ledger</a>
<p><label>Ledger CSV <input id="file" type="file" accept=".csv"></label>
<button id="send">Import ledger</button></p>
<h2>Ticket queue</h2>
<label>Account <input id="account"></label><button id="search">Search tickets</button>
<div id="results"></div>
<form id="edit" hidden>
<h3 id="ticket"></h3>
<label>Team <select id="team"><option>Support<option>Billing<option>Sales</select></label>
<label>Priority <select id="priority"><option>Normal<option>High<option>Low</select></label>
<p><label>Internal note <input id="note" size="32"></label>
<label><input type="checkbox" id="follow">Follow up</label></p>
<button>Save ticket</button></form><output id="status"></output>
<script>
const el = id => document.getElementById(id);
async function submit(path,body){
  const r = await fetch(path, {method:'POST', body});
  el('status').textContent = await r.text();
}
el('send').onclick = () => {
  if (el('file').files.length) submit('import',el('file').files[0]);
};
el('search').onclick = () => {
  el('results').replaceChildren();
  el('edit').hidden = true;
  for (const [id,customer,subject] of [['4280','Northwind','Late delivery'],
      ['4281','Northwind','Duplicate charge'],['4282','Contoso','Login issue']]){
    if (!customer.toLowerCase().includes(el('account').value.toLowerCase())) continue;
    const b = document.createElement('button');
    b.textContent = id+' '+customer+' '+subject;
    b.onclick = () => {
      el('edit').hidden = false;
      el('ticket').textContent = 'Ticket '+id;
      el('edit').onsubmit = e => {
        e.preventDefault();
        submit('save',JSON.stringify({ticket:id,team:el('team').value,
          priority:el('priority').value,note:el('note').value,follow:el('follow').checked}));
      };
    };
    el('results').append(b);
  }
};
</script>"""


# Skydive's own speed test (the 60 s grid clip in the post): a target appears in a random
# cell of a 12x12 grid; click it and the next one appears. Scores hits and avg reaction.
AIM = """<!doctype html><meta charset=utf-8><title>Aim benchmark</title>
<style>body{font:18px system-ui;margin:2em auto;max-width:600px}
#g{position:relative;width:420px;height:420px;background:#1b2330;
background-image:linear-gradient(#34405a 1px,transparent 1px),linear-gradient(90deg,#34405a 1px,transparent 1px);background-size:35px 35px}
#g button{position:absolute;width:33px;height:33px;border:0;background:#3b9bff;padding:0}</style>
<h1 id=s>Press Start: 60 seconds</h1><button id=start>Start</button><div id=g></div>
<script>
const g = document.getElementById('g'), s = document.getElementById('s');
let hits = 0, sum = 0, shown, t = document.createElement('button');
t.textContent = 'Target'; t.style.fontSize = '0';
function place(){ const i = Math.floor(Math.random()*144);
  t.style.left = (i%12)*35+1+'px'; t.style.top = Math.floor(i/12)*35+1+'px'; shown = performance.now(); }
t.onclick = () => { hits++; sum += performance.now() - shown; place();
  s.textContent = `Hits ${hits}, avg reaction ${Math.round(sum/hits)} ms`; };
document.getElementById('start').onclick = e => { e.target.remove(); g.append(t); place();
  setTimeout(() => { t.remove(); const avg = hits ? Math.round(sum/hits) : null;
    s.textContent = `Time's up: ${hits} hits in 60 s, avg reaction ${avg} ms`;
    fetch('aim', {method:'POST', body: JSON.stringify({hits, avg_ms: avg})}); }, 60000); };
</script>"""


def record(run, task, ok, **extra):
    print(json.dumps(dict(run=run, task=task, ok=ok, end_ms=time.time_ns() // 10**6, **extra)), flush=True)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, body, mime="text/plain", filename=None):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        if filename:
            self.send_header("Content-Disposition", f'attachment; filename="{filename}"')
        self.end_headers()
        self.wfile.write(body)

    def handle_task(self):
        match = re.fullmatch(f"/{token}/([a-z0-9-]{{1,32}})/(export|import|save|aim)?", self.path)
        if not match or self.headers.get("Host") != host:
            return self.send_error(404)
        run, action = match.groups()
        if self.command == "GET":
            if not action:
                return self.reply(PAGE.encode(), "text/html; charset=utf-8")
            if action == "aim":
                return self.reply(AIM.encode(), "text/html; charset=utf-8")
            if action != "export":
                return self.send_error(405)
            dest = Path.home() / "Downloads" / f"cu-bench-{token}-{run}.csv"
            if dest.exists():
                return self.send_error(409)
            start = time.monotonic()
            self.reply(DATA, "text/csv", dest.name)
            while time.monotonic() - start < 10:
                if dest.is_file() and dest.stat().st_size == len(DATA):
                    ok = hashlib.sha256(dest.read_bytes()).hexdigest() == DIGEST
                    return record(run, action, ok, request_ms=round((time.monotonic()-start)*1000))
                time.sleep(.005)
            return record(run, action, False, error="No complete file in ~/Downloads")
        if self.headers.get("Origin") != f"http://{host}":
            return self.send_error(403)
        n = int(self.headers.get("Content-Length", "0"))
        if not 0 < n <= len(DATA):
            return self.send_error(400)
        body = self.rfile.read(n)
        if action == "aim":
            d = json.loads(body)
            record(run, "aim", True, hits=d.get("hits"), avg_ms=d.get("avg_ms"))
            return self.reply(b"ok")
        if action == "import":
            ok = hashlib.sha256(body).hexdigest() == DIGEST
            message = b"Ledger verified"
        elif action == "save":
            try:
                ok = json.loads(body) == EXPECTED
            except ValueError:
                ok = False
            message = b"Ticket saved"
        else:
            return self.send_error(405)
        record(run, action, ok)
        self.reply(message if ok else b"Validation failed")

    do_GET = do_POST = handle_task


if __name__ == "__main__":
    token = secrets.token_hex(4)
    with tempfile.TemporaryDirectory(prefix="cu-bench-", dir="/tmp") as folder, \
            ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        host = f"127.0.0.1:{server.server_port}"
        ledger = Path(folder) / "ledger.csv"
        ledger.write_bytes(DATA)
        print(f"http://{host}/{token}/RUN/  upload {ledger}  bytes {len(DATA)}  sha256 {DIGEST}", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
