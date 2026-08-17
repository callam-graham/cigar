#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -1)
: "${version:?unable to determine package version}"
binary="$root/target/release/cigar"
test -x "$binary" || {
    echo "error: $binary is missing or is not executable; run cargo build --release first" >&2
    exit 1
}
pkgroot="$root/dist/cigar_${version}_amd64"
rm -rf "$pkgroot"
mkdir -p "$pkgroot/DEBIAN" "$pkgroot/usr/bin"
install -m 0755 "$binary" "$pkgroot/usr/bin/cigar"
install -Dm0644 "$root/LICENSE" "$pkgroot/usr/share/doc/cigar/copyright"
cat > "$pkgroot/DEBIAN/control" <<EOF
Package: cigar
Version: $version
Section: editors
Priority: optional
Architecture: amd64
Depends: libc6, libgcc-s1
Maintainer: Callam Graham <364034950+callam-graham@users.noreply.github.com>
Description: Cigar terminal text editor
 A terminal text editor written in Rust.
EOF
dpkg-deb --build "$pkgroot" "$root/dist/cigar_${version}_amd64.deb" >/dev/null
rm -rf "$pkgroot"
printf '%s\n' "$root/dist/cigar_${version}_amd64.deb"
