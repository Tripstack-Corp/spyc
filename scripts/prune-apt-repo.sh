#!/usr/bin/env bash
# Prune prerelease .debs from spyc's flat apt repo.
#
# The apt archive carries stable releases only (RELEASE_ENGINEERING.md §8): an
# rc reaches its testers as a GitHub pre-release, and `apt.yml` refuses to
# publish one. Every release, rcs included, is a candidate when `apt.yml` plans
# the archive, so this is where the rcs leave it.
#
# Policy:
#   * A prerelease (tilde in the version, e.g. `3.0.0~rc.2`) is DELETED, whether
#     or not its final release has shipped. A stable release published while
#     another version is in its soak (a 2.4.1 during 3.0.0's rcs) adds no rc.
#   * Stable releases are NEVER pruned: users legitimately pin an old version.
#
# Run this AFTER copying the newly built debs in and BEFORE regenerating the
# index, so `Packages` / `Release` / `InRelease` are rebuilt and re-signed over
# the pruned set. Deleting debs without reindexing leaves the signed index
# advertising files that no longer exist, which fails apt's hash check.
#
# Usage: prune-apt-repo.sh [--dry-run] <repo-dir>
set -euo pipefail

DRY_RUN=0
REPO=""

while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
        -*) echo "unknown flag: $1" >&2; exit 2 ;;
        *) REPO="$1"; shift ;;
    esac
done

[ -n "$REPO" ] || { echo "usage: $(basename "$0") [--dry-run] <repo-dir>" >&2; exit 2; }
[ -d "$REPO" ] || { echo "not a directory: $REPO" >&2; exit 2; }

cd "$REPO"

# Every version present. Filenames are `spyc_<version>_<arch>.deb`; the
# version field never contains `_`.
versions=$(ls spyc_*_*.deb 2>/dev/null | sed -n 's/^spyc_\(.*\)_[^_]*\.deb$/\1/p' | sort -u || true)
if [ -z "$versions" ]; then
    echo "prune: no debs in $REPO — nothing to do"
    exit 0
fi

prereleases=$(printf '%s\n' "$versions" | grep '~' || true)
if [ -z "$prereleases" ]; then
    echo "prune: no prerelease debs — nothing to do (kept $(printf '%s\n' "$versions" | wc -l | tr -d ' ') version(s))"
    exit 0
fi

removed=0
for ver in $prereleases; do
    for f in spyc_"$ver"_*.deb; do
        [ -e "$f" ] || continue
        if [ "$DRY_RUN" -eq 1 ]; then
            echo "prune: would remove $f"
        else
            rm -f -- "$f"
            echo "prune: removed $f"
        fi
        removed=$((removed + 1))
    done
done

verb=$([ "$DRY_RUN" -eq 1 ] && echo "would remove" || echo "removed")
echo "prune: $verb $removed file(s); kept $(ls spyc_*_*.deb 2>/dev/null | wc -l | tr -d ' ')"
