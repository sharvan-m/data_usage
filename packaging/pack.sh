#!/bin/sh
# Makes the .tar.gz and .deb: pack.sh <program> <amd64|arm64> <version> <output folder>
set -eu
here=$(cd "$(dirname "$0")" && pwd)
exe=$1; arch=$2; version=$3; out=$4
case $arch in amd64) label=x64 ;; *) label=$arch ;; esac
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
mkdir -p "$out"

d="$tmp/data-usage-$version"
mkdir "$d"
install -m 755 "$exe" "$d/data-usage"
install -m 755 "$here/install.sh" "$d/install.sh"
install -m 644 "$here/data-usage.desktop" "$here/../assets/logo.png" "$d/"
mv "$d/logo.png" "$d/data-usage.png"
tar -C "$tmp" --owner=0 --group=0 -czf "$out/DataUsage-linux-$label.tar.gz" "data-usage-$version"

p="$tmp/deb"
mkdir -p "$p/DEBIAN" "$p/usr/bin" "$p/usr/share/applications" "$p/usr/share/icons/hicolor/256x256/apps"
chmod -R 755 "$p"
install -m 755 "$exe" "$p/usr/bin/data-usage"
install -m 644 "$here/data-usage.desktop" "$p/usr/share/applications/"
install -m 644 "$here/../assets/logo.png" "$p/usr/share/icons/hicolor/256x256/apps/data-usage.png"
cat > "$p/DEBIAN/control" <<END
Package: data-usage
Version: $version
Architecture: $arch
Maintainer: Sharvan M <206842264+sharvan-m@users.noreply.github.com>
Section: net
Priority: optional
Recommends: curl, libnotify-bin, xdg-utils
Suggests: zenity, network-manager
Homepage: https://github.com/sharvan-m/data_usage
Description: See how much internet data you use, by network and app
 A small, fast data usage monitor. Everything stays on this computer.
END
dpkg-deb --root-owner-group --build "$p" "$out/DataUsage-linux-$label.deb" >/dev/null
