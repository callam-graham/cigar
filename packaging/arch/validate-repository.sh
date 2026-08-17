#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=$($root/packaging/version.sh)
package=${1:-"$root/dist/cigar-$version-1-x86_64.pkg.tar.gz"}
command -v repo-add >/dev/null 2>&1 || { echo "error: repo-add is required for Arch repository validation" >&2; exit 1; }
"$root/packaging/arch/validate-package.sh" "$package"
stage=$(mktemp -d "${TMPDIR:-/tmp}/cigar-arch-repo.XXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM
install -m 0644 "$package" "$stage/$(basename "$package")"
repo-add "$stage/cigar.db.tar.gz" "$stage/$(basename "$package")" >/dev/null
test -L "$stage/cigar.db" && test -f "$stage/cigar.db.tar.gz"
entry=$(bsdtar -tf "$stage/cigar.db.tar.gz" | sed -n 's,/desc$,,p')
test "$entry" = "cigar-$version-1" || { echo "error: repository selects unexpected package: $entry" >&2; exit 1; }
desc=$(bsdtar -xOf "$stage/cigar.db.tar.gz" "$entry/desc")
printf '%s\n' "$desc" | grep -qx "cigar-$version-1-x86_64.pkg.tar.gz"
printf '%s\n' "$desc" | grep -qx 'cigar'
printf 'validated Arch repository; single-version retention makes %s-1 the upgrade candidate\n' "$version"
