#!/bin/bash
# Lets a copy of the app that thinks it is old update itself from GitHub, both ways it can be installed.
# update_test.sh <program built with an old version number> <amd64|arm64>. Needs Xvfb, openbox, xdotool, curl and sudo.
set -euo pipefail
old=$(realpath "$1"); arch=$2; here=$(cd "$(dirname "$0")" && pwd)
was=$("$old" --version); tmp=$(mktemp -d)
export DISPLAY=:78 HOME="$tmp/home"; mkdir -p "$HOME" "$tmp/shim"
unset XDG_DATA_HOME XDG_CONFIG_HOME
Xvfb :78 -screen 0 1400x900x24 >/dev/null 2>&1 & x=$!
trap 'pkill -x data-usage || true; kill $x || true' EXIT
sleep 1; openbox >/dev/null 2>&1 & sleep 1
# Nobody is here to type a password, so sudo stands in for the system's question.
printf '#!/bin/sh\n[ "$1" = --version ] && exit 0\n[ -e "%s/refuse" ] && touch "%s/asked" && exit 126\nexec sudo -n "$@"\n' "$tmp" "$tmp" > "$tmp/shim/pkexec"
chmod +x "$tmp/shim/pkexec"; export PATH="$tmp/shim:$PATH"

window() { xdotool search --name '^Data Usage$' 2>/dev/null | tail -1; }
# The top button above "Refresh". It sits higher when the message under it takes two or three lines.
press() { xdotool mousemove --window "$1" 120 683 click 1; sleep 0.7; xdotool mousemove --window "$1" 120 659 click 1; } 2>/dev/null
trial() { # <program> <name of the download>
    local file="$HOME/.local/share/data-usage/update/$2" w first pid
    "$1" & first=$!
    for _ in $(seq 60); do [ -s "$file" ] && break; sleep 1; done
    test -s "$file"; sleep 3; w=$(window)
    if [ "$2" != "${2%.deb}" ]; then # permission refused: nothing changes, and it can be tried again
        touch "$tmp/refuse"; press "$w"; sleep 2; rm "$tmp/refuse"
        test -e "$tmp/asked"
        test "$("$1" --version)" = "$was"; kill -0 $first
    fi
    press "$w" || true # the window may be gone before the second click
    for _ in $(seq 40); do [ "$("$1" --version 2>/dev/null)" != "$was" ] && break; sleep 1; done
    test "$("$1" --version)" != "$was"
    sleep 6
    if kill -0 $first 2>/dev/null; then echo "the old version is still running"; exit 1; fi
    test -n "$(window)"
    # The window and the recorder both run the new file. A replaced one is shown as deleted.
    test "$(pgrep -xc data-usage)" = 2
    for pid in $(pgrep -x data-usage); do test "$(readlink "/proc/$pid/exe")" = "$1"; done
    echo "$2: $was -> $("$1" --version)"
    pkill -x data-usage; sleep 2
}
case $arch in amd64) label=x64 ;; *) label=$arch ;; esac
mkdir -p "$HOME/.local/bin"; install -m 755 "$old" "$HOME/.local/bin/data-usage"
trial "$HOME/.local/bin/data-usage" "DataUsage-linux-$label.tar.gz"
"$here/pack.sh" "$old" "$arch" "${was##* }" "$tmp/deb"
sudo dpkg -i --force-downgrade "$tmp/deb/DataUsage-linux-$label.deb" >/dev/null
trial /usr/bin/data-usage "DataUsage-linux-$label.deb"
echo "updates work"
