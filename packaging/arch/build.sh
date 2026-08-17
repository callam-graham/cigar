#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$root/Cargo.toml" | head -1)
: "${version:?unable to determine package version}"

template="$root/packaging/arch/PKGBUILD.in"
test -f "$template" || {
    echo "error: missing tracked PKGBUILD template: $template" >&2
    exit 1
}
test -f "$root/LICENSE" || {
    echo "error: missing package license: $root/LICENSE" >&2
    exit 1
}

command -v makepkg >/dev/null 2>&1 || {
    echo "error: makepkg is required to build the Arch package" >&2
    exit 1
}

binary="$root/target/release/cigar"
test -x "$binary" || {
    echo "error: $binary is missing or is not executable; run cargo build --release first" >&2
    exit 1
}

stage=$(mktemp -d "${TMPDIR:-/tmp}/cigar-makepkg.XXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM

sed "s/@VERSION@/$version/" "$template" > "$stage/PKGBUILD"
install -m 0755 "$binary" "$stage/cigar"
install -m 0644 "$root/LICENSE" "$stage/LICENSE"

# makepkg intentionally refuses to run as root. Forgejo's container jobs run as
# root, so hand the isolated staging directory to the standard unprivileged user.
if [ "$(id -u)" -eq 0 ]; then
    command -v runuser >/dev/null 2>&1 || {
        echo "error: runuser is required when building the package as root" >&2
        exit 1
    }
    chown -R nobody "$stage"
    runuser -u nobody -- sh -c 'cd "$1" && exec env PKGEXT=.pkg.tar.gz makepkg --noconfirm --clean --cleanbuild --force' sh "$stage"
else
    (cd "$stage" && env PKGEXT=.pkg.tar.gz makepkg --noconfirm --clean --cleanbuild --force)
fi

if [ "$(id -u)" -eq 0 ]; then
    package_list=$(runuser -u nobody -- sh -c 'cd "$1" && env PKGEXT=.pkg.tar.gz makepkg --packagelist' sh "$stage")
else
    package_list=$(cd "$stage" && env PKGEXT=.pkg.tar.gz makepkg --packagelist)
fi
set -- $package_list
test "$#" -eq 1 || {
    echo "error: expected exactly one package from makepkg --packagelist, got $#" >&2
    exit 1
}
artifact=$1
case "$artifact" in
    "$stage"/*) ;;
    *) artifact="$stage/$artifact" ;;
esac
test -f "$artifact" || { echo "error: makepkg did not produce $artifact" >&2; exit 1; }
mkdir -p "$root/dist"
destination="$root/dist/$(basename "$artifact")"
install -m 0644 "$artifact" "$destination"
printf '%s\n' "$destination"
