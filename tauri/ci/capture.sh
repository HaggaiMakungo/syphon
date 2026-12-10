#!/usr/bin/env bash
# capture.sh <macOS|Linux> <app-executable> <out-dir>: run the app in demo mode and screenshot its window.
set -euo pipefail
os="$1"; exe="$2"; out="$3"
mkdir -p "$out"
export SYPHON_DEMO=1 SYPHON_DEMO_GEOMETRY="$out/geometry.json"
# Headless WebKitGTK renders blank with GPU compositing paths; harmless elsewhere.
export WEBKIT_DISABLE_COMPOSITING_MODE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1
rm -f "$SYPHON_DEMO_GEOMETRY"
"$exe" > "$out/app.log" 2>&1 &
pid=$!
for _ in $(seq 1 60); do [ -s "$SYPHON_DEMO_GEOMETRY" ] && break; sleep 0.5; done
if [ ! -s "$SYPHON_DEMO_GEOMETRY" ]; then
  echo "The app never reported its window geometry:"; cat "$out/app.log"; kill "$pid" || true; exit 1
fi
sleep 1.5
if [ "$os" = "macOS" ]; then screencapture -x "$out/full.png"; else import -window root "$out/full.png"; fi
kill "$pid" || true
python3 "$(dirname "$0")/crop.py" "$out/full.png" "$out/geometry.json" "$out/shot.png"
