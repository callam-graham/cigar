#!/bin/sh
set -eu
repo=${1:-}
expected_version=${2:-}
test -n "$repo" || { echo "usage: $0 REPOSITORY_ROOT [EXPECTED_VERSION]" >&2; exit 2; }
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
stanzas=$(awk 'BEGIN { RS="" } NF { count++ } END { print count+0 }' "$packages")
test "$stanzas" -eq 1 || { echo "error: expected exactly one package stanza, found $stanzas" >&2; exit 1; }
test "$(sed -n 's/^Package: //p' "$packages")" = cigar || { echo "error: repository package is not cigar" >&2; exit 1; }
test "$(sed -n 's/^Architecture: //p' "$packages")" = amd64 || { echo "error: repository architecture is not amd64" >&2; exit 1; }
artifact="$repo/$filenames"
test "$(sed -n 's/^Size: //p' "$packages")" = "$(wc -c < "$artifact" | tr -d ' ')" || { echo "error: repository package size does not match metadata" >&2; exit 1; }
test "$(sed -n 's/^SHA256: //p' "$packages")" = "$(sha256sum "$artifact" | cut -d' ' -f1)" || { echo "error: repository package checksum does not match metadata" >&2; exit 1; }
if test -n "$expected_version"; then
    expected_filename="pool/cigar_${expected_version}_amd64.deb"
    test "$filenames" = "$expected_filename" || { echo "error: expected Filename $expected_filename, found $filenames" >&2; exit 1; }
    test "$(sed -n 's/^Version: //p' "$packages")" = "$expected_version" || { echo "error: repository version does not match $expected_version" >&2; exit 1; }
fi
grep -q '^Suite: stable$' "$repo/dists/stable/Release"
grep -q '^Components: main$' "$repo/dists/stable/Release"
grep -q '^Architectures: amd64$' "$repo/dists/stable/Release"
printf 'validated Debian repository at %s\n' "$repo"
