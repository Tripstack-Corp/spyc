#!/usr/bin/env bash
# What a Homebrew or apt run does with a release tag: publish it, dry-run it,
# or refuse.
#
# An rc updates neither the Homebrew tap nor the apt archive: those channels
# carry stable releases only, and an rc reaches its testers as a GitHub
# pre-release. A tag is an rc when it has a `-` in it (`v3.0.0-rc.1`) or its
# release is marked a prerelease. A dry run does everything but publish, so it
# takes any tag, an rc's included: that is how an rc.1 exercises both channels
# before its stable release does.
#
# Usage: release-channel-mode.sh <tag> <prerelease: true|false> <dry_run: true|false>
# Prints `publish` or `dry-run`. Exits 1, saying why, for an rc that isn't a
# dry run, and 2 for bad arguments.
set -euo pipefail

[ $# -eq 3 ] || { echo "usage: $(basename "$0") <tag> <prerelease: true|false> <dry_run: true|false>" >&2; exit 2; }
tag="$1" prerelease="$2" dry_run="$3"

case "$tag" in
    v[0-9]*) ;;
    *) echo "::error::'$tag' is not a release tag (vN.M.P or vN.M.P-rc.K)" >&2; exit 2 ;;
esac
for flag in "$prerelease" "$dry_run"; do
    case "$flag" in
        true|false) ;;
        *) echo "::error::expected true or false, got '$flag'" >&2; exit 2 ;;
    esac
done

if [ "$dry_run" = true ]; then
    echo dry-run
    exit 0
fi
case "$tag" in
    *-*) rc=true ;;
    *) rc="$prerelease" ;;
esac
if [ "$rc" = true ]; then
    echo "::error::$tag is a prerelease: Homebrew and apt carry stable releases only. Dispatch with dry_run=true to rehearse it without publishing." >&2
    exit 1
fi
echo publish
