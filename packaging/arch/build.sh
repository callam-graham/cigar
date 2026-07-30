#!/bin/sh
set -eu
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
: "${version:?unable to determine package version}"
mkdir -p dist
cat > PKGBUILD <<EOF
pkgname=cigar
pkgver=$version
pkgrel=1
pkgdesc='Cigar terminal text editor'
arch=('x86_64')
license=('MIT')
makedepends=('rust')
source=()
sha256sums=()
build() { cargo build --locked --release; }
package() { install -Dm755 target/release/cigar "\$pkgdir/usr/bin/cigar"; }
EOF
makepkg --force --nodeps --noconfirm >/dev/null
mv ./*.pkg.tar.* dist/
rm -f PKGBUILD
printf '%s\n' dist/*.pkg.tar.*
