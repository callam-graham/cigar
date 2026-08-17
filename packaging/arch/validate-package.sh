#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=$($root/packaging/version.sh)
package=${1:-"$root/dist/cigar-$version-1-x86_64.pkg.tar.gz"}
test "$(basename "$package")" = "cigar-$version-1-x86_64.pkg.tar.gz" || { echo "error: unexpected Arch artifact name: $package" >&2; exit 1; }
command -v pacman >/dev/null 2>&1 || { echo "error: pacman is required for Arch validation" >&2; exit 1; }
pacman -Qip "$package" | grep -Eq '^Name[[:space:]]*: cigar$'
pacman -Qip "$package" | grep -Eq "^Version[[:space:]]*: $version-1$"
pacman -Qip "$package" | grep -Eq '^Depends On[[:space:]]*:.*glibc.*gcc-libs'
pacman -Qlp "$package" | grep -Eq 'cigar /usr/bin/cigar$'
pacman -Qlp "$package" | grep -Eq 'cigar /usr/share/licenses/cigar/LICENSE$'
printf 'validated Arch package %s\n' "$package"
