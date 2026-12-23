#!/bin/bash
# Tries the finished Linux app for real: counts a download, opens the window, clicks and types in it.
# smoke.sh <program> <folder for pictures>. Needs Xvfb, openbox, xdotool, imagemagick, curl and python3.
set -euo pipefail
exe=$(realpath "$1"); out=$(mkdir -p "$2"; realpath "$2")
export XDG_DATA_HOME=$(mktemp -d) XDG_CONFIG_HOME=$(mktemp -d) DISPLAY=:77
h="$XDG_DATA_HOME/data-usage/history.txt"
Xvfb :77 -screen 0 1400x900x24 >/dev/null 2>&1 & x=$!
trap 'pkill -x "$(basename "$exe" | cut -c1-15)" || true; kill $x || true' EXIT
sleep 1; openbox >/dev/null 2>&1 & sleep 1

"$exe" --version
"$exe" & app=$!
sleep 4
w=$(xdotool search --name '^Data Usage$' | tail -1)
import -window root "$out/1-start.png"

# 20 MB by python, slowly enough to be seen by the recorder.
python3 - <<'PY'
import time, urllib.request
r = urllib.request.urlopen(urllib.request.Request("https://speed.cloudflare.com/__down?bytes=20000000", headers={"User-Agent": "Mozilla/5.0"}))
n = 0
while True:
    b = r.read(1_000_000)
    if not b: break
    n += len(b); time.sleep(0.3)
time.sleep(3)
assert n == 20_000_000, n
PY
xdotool mousemove --window "$w" 120 748 click 1; sleep 2 # Refresh
import -window root "$out/2-counted.png"
python3 - "$h" <<'PY'
import sys
ids, apps, days = [], {}, 0
for l in open(sys.argv[1], encoding="utf-8"):
    p = l.rstrip("\n").split("\t")
    if p[0] == "i": ids.append(p[1])
    if p[0] == "d": days += int(p[2]) + int(p[3])
    if p[0] == "a":
        for r in p[2].split():
            i, a, b = map(int, r.split(":")); apps[ids[i]] = apps.get(ids[i], 0) + a + b
print("total", days, apps)
py = sum(v for k, v in apps.items() if "python" in k)
assert 19_000_000 < py < 22_000_000, f"python used {py}"
assert sum(apps.values()) == days >= py
PY

xdotool mousemove --window "$w" 1120 136 click 1; sleep 0.3; xdotool type --window "$w" pyth; sleep 1
import -window root "$out/3-search.png"
xdotool mousemove --window "$w" 70 155 click 1; sleep 1
import -window root "$out/4-settings.png"
xdotool mousemove --window "$w" 1086 346 click 1; sleep 1 # Record from sign-in
grep -q -- '--record' "$XDG_CONFIG_HOME/autostart/data-usage-recorder.desktop"
xdotool mousemove --window "$w" 1151 17 click 1; sleep 1 # maximize
import -window root "$out/5-maximized.png"
xdotool getwindowgeometry "$w"

"$exe"; kill -0 $app # a second start only shows the first
cpu() { awk '{print $14+$15}' "/proc/$1/stat"; }
rec=$(pgrep -f -- '--record' | head -1)
a=$(cpu $app); b=$(cpu "$rec"); sleep 10
echo "cpu in 10 s: window $(( $(cpu $app) - a ))0 ms, recorder $(( $(cpu "$rec") - b ))0 ms"
grep -H VmRSS /proc/$app/status "/proc/$rec/status"
xdotool mousemove --window "$w" 1377 17 click 1; sleep 1 # the close button
if kill -0 $app 2>/dev/null; then echo "the window didn't close"; exit 1; fi
kill -0 "$rec" # keeps recording
# Opened again, the saved numbers are back; and it takes a window torn away by force without complaint.
"$exe" & app=$!
sleep 3; w=$(xdotool search --name '^Data Usage$' | tail -1)
import -window root "$out/6-again.png"
xdotool windowclose "$w"; wait $app
test "$(pgrep -fc -- '--record')" = 1
kill -TERM "$rec"; sleep 1; test -s "$h"
echo "all good"
