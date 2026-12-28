#!/usr/bin/env bash
# The PipeWire crates need newer headers than Ubuntu 22.04 has (0.3.48). This takes those
# of Ubuntu 24.04 for compiling and leaves the library itself, so the program still runs
# with the old one. Prints the folder for PKG_CONFIG_PATH.
set -euo pipefail
into=${1:?where to put the headers}
mkdir -p "$into"
cd "$into"
list=/etc/apt/sources.list.d/noble-headers.list
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu noble main" |
  sudo tee "$list" > /dev/null
sudo apt-get update -qq >&2
apt-get download libpipewire-0.3-dev/noble libspa-0.2-dev/noble >&2
sudo rm "$list"
sudo apt-get update -qq >&2
for package in ./*.deb; do dpkg-deb -x "$package" .; done
pc="$into/usr/lib/x86_64-linux-gnu/pkgconfig"
sed -i "s|^includedir=.*|includedir=$into/usr/include|" "$pc"/*.pc
grep -H "includedir\|libdir\|Version\|Cflags" "$pc"/*.pc >&2
echo "$pc"
