#!/bin/sh
set -eu
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
: "${version:?unable to determine package version}"
root=$(pwd)
pkgroot="$root/dist/cigar_${version}_amd64"
rm -rf "$pkgroot"
mkdir -p "$pkgroot/DEBIAN" "$pkgroot/usr/bin"
install -m 0755 target/release/cigar "$pkgroot/usr/bin/cigar"
cat > "$pkgroot/DEBIAN/control" <<EOF
Package: cigar
Version: $version
Section: editors
Priority: optional
Architecture: amd64
Maintainer: Callam Graham <364034950+callam-graham@users.noreply.github.com>
Description: Cigar terminal text editor
 A terminal text editor written in Rust.
EOF
dpkg-deb --build "$pkgroot" "$root/dist/cigar_${version}_amd64.deb" >/dev/null
rm -rf "$pkgroot"
printf '%s\n' "$root/dist/cigar_${version}_amd64.deb"
