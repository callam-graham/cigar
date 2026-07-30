#!/bin/sh
set -eu
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
: "${version:?unable to determine package version}"
mkdir -p dist package/usr/bin package
install -m 0755 target/release/cigar package/usr/bin/cigar
cat > package/.PKGINFO <<EOF
pkgname = cigar
pkgbase = cigar
pkgver = ${version}-1
pkgdesc = Cigar terminal text editor
url = https://github.com/callam-graham/cigar
builddate = 0
packager = Callam Graham
size = $(du -sb package/usr | cut -f1)
arch = x86_64
license = MIT
EOF
rm -f dist/*.pkg.tar.gz
tar -C package -czf "dist/cigar-${version}-1-x86_64.pkg.tar.gz" .PKGINFO usr
rm -rf package
printf '%s\n' dist/*.pkg.tar.gz
