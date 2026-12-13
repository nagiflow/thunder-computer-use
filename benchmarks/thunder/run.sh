#!/bin/sh
# Run Codex's browser fixtures (benchmarks/workflows.py) through thunder-cu.
# 1. python3 benchmarks/workflows.py  (prints: URL  upload PATH ...)
# 2. benchmarks/thunder/run.sh "<that whole first line>" [thunder-cu] [runs]
# Set THUNDER_BROWSER_SOCKET to pin a browser profile when several are running.
set -eu
LINE="$1"; EXE="${2:-target/release/thunder-cu}"; N="${3:-5}"
BASE=$(echo "$LINE" | awk '{print $1}'); LEDGER=$(echo "$LINE" | awk '{print $3}')
DIR="$(cd "$(dirname "$0")" && pwd)"
js() { "$EXE" run "$1" 2>&1 | grep '"ms"' || echo '{"error":true}'; }
for i in $(seq 1 "$N"); do echo "ticket   $(js "const BASE='$BASE', RUNID='t$i$$'; $(cat "$DIR/ticket.js")")"; done
for i in $(seq 1 "$N"); do echo "upload   $(js "const BASE='$BASE', RUNID='u$i$$', LEDGER='$LEDGER'; $(cat "$DIR/upload.js")")"; done
for i in $(seq 1 "$N"); do echo "download $(js "const BASE='$BASE', RUNID='d$i$$'; $(cat "$DIR/download.js")")"; done
for q in Shinkansen Origami "Mount Fuji" Kyoto Matcha "Tokyo Tower"; do echo "search   $(js "const QUERY='$q'; $(cat "$DIR/search.js")")"; done
