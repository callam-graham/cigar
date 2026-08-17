#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
package=${1:-"$root/dist/cigar_$($root/packaging/version.sh)_amd64.deb"}
output=${2:-}
test -n "$output" || { echo "usage: $0 PACKAGE OUTPUT_DIRECTORY" >&2; exit 2; }
package=$(CDPATH= cd -- "$(dirname -- "$package")" && pwd)/$(basename "$package")
case "$output" in /*) ;; *) output="$(pwd)/$output" ;; esac
test -f "$package" || { echo "error: package not found: $package" >&2; exit 1; }
test ! -e "$output" || { echo "error: output already exists: $output" >&2; exit 1; }
command -v dpkg-scanpackages >/dev/null 2>&1 || { echo "error: dpkg-scanpackages is required" >&2; exit 1; }
command -v apt-ftparchive >/dev/null 2>&1 || { echo "error: apt-ftparchive is required" >&2; exit 1; }

stage=$(mktemp -d "${TMPDIR:-/tmp}/cigar-debian-repo.XXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM
mkdir -p "$stage/pool" "$stage/dists/stable/main/binary-amd64"
install -m 0644 "$package" "$stage/pool/$(basename "$package")"
(
    cd "$stage"
    dpkg-scanpackages pool /dev/null > dists/stable/main/binary-amd64/Packages
    gzip -n -9 -c dists/stable/main/binary-amd64/Packages > dists/stable/main/binary-amd64/Packages.gz
    apt-ftparchive -o APT::FTPArchive::Release::Origin=Cigar \
        -o APT::FTPArchive::Release::Label=Cigar \
        -o APT::FTPArchive::Release::Suite=stable \
        -o APT::FTPArchive::Release::Codename=stable \
        -o APT::FTPArchive::Release::Architectures=amd64 \
        -o APT::FTPArchive::Release::Components=main \
        release dists/stable > dists/stable/Release
)
"$root/packaging/debian/validate-repository.sh" "$stage"
mv "$stage" "$output"
trap - EXIT HUP INT TERM
printf '%s\n' "$output"
