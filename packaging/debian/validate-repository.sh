#!/bin/sh
set -eu
repo=${1:-}
test -n "$repo" || { echo "usage: $0 REPOSITORY_ROOT" >&2; exit 2; }
packages="$repo/dists/stable/main/binary-amd64/Packages"
test -s "$packages" && test -s "$packages.gz" && test -s "$repo/dists/stable/Release" || {
    echo "error: incomplete Debian repository metadata" >&2; exit 1;
}
gzip -cd "$packages.gz" | cmp -s - "$packages" || { echo "error: Packages.gz differs from Packages" >&2; exit 1; }
filenames=$(sed -n 's/^Filename: //p' "$packages")
test -n "$filenames" || { echo "error: Packages has no Filename entries" >&2; exit 1; }
count=$(printf '%s\n' "$filenames" | wc -l)
while IFS= read -r filename; do
    case "$filename" in pool/*) ;; *) echo "error: non-relative or unexpected Filename: $filename" >&2; exit 1;; esac
    test -f "$repo/$filename" || { echo "error: Filename does not exist: $filename" >&2; exit 1; }
    dpkg-deb --info "$repo/$filename" >/dev/null
done <<EOF
$filenames
EOF
test "$count" -eq 1 || { echo "error: expected exactly one published Debian package, found $count" >&2; exit 1; }
grep -q '^Suite: stable$' "$repo/dists/stable/Release"
grep -q '^Components: main$' "$repo/dists/stable/Release"
grep -q '^Architectures: amd64$' "$repo/dists/stable/Release"
printf 'validated Debian repository at %s\n' "$repo"
