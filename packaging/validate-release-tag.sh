#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tag=${1:-${GITHUB_REF_NAME:-}}
case "$tag" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "error: release tag must match vMAJOR.MINOR.PATCH: $tag" >&2; exit 1 ;;
esac
printf '%s\n' "$tag" | grep -Eq '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' || {
    echo "error: release tag must strictly match vMAJOR.MINOR.PATCH: $tag" >&2
    exit 1
}
version=$($root/packaging/version.sh)
test "$tag" = "v$version" || {
    echo "error: tag $tag does not match Cargo version $version" >&2
    exit 1
}
printf 'validated release tag %s\n' "$tag"
