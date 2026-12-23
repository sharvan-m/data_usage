#!/bin/sh
# Installs Data Usage for you alone, without administrator rights. "./install.sh remove" takes it away again.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"
share="${XDG_DATA_HOME:-$HOME/.local/share}"
if [ "${1:-}" = remove ]; then
    pkill -TERM -u "$(id -u)" -x data-usage || true
    rm -f "$bin/data-usage" "$share/applications/data-usage.desktop" "$share/icons/hicolor/256x256/apps/data-usage.png" "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/data-usage-recorder.desktop"
    echo "Removed. Your history is still in $share/data-usage; delete that folder too if you don't need it."
    exit 0
fi
mkdir -p "$bin" "$share/applications" "$share/icons/hicolor/256x256/apps"
# Replaced in one step, so it also works while the app is running.
cp "$here/data-usage" "$bin/.data-usage.new"
chmod 755 "$bin/.data-usage.new"
mv -f "$bin/.data-usage.new" "$bin/data-usage"
sed "s|^Exec=.*|Exec=\"$bin/data-usage\"|" "$here/data-usage.desktop" > "$share/applications/data-usage.desktop"
cp "$here/data-usage.png" "$share/icons/hicolor/256x256/apps/data-usage.png"
echo "Installed. Open \"Data Usage\" from your apps menu."
