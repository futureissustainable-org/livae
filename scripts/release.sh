#!/bin/bash
# Publish what is in dist/ as the newest GitHub release, with the latest.json every installed Livae reads. CI runs it
# after a push to main, once every check passed. The release goes out complete or not at all: GitHub publishes it only
# after the last file is up. `--dry-run`: write dist/latest.json and dist/notes.md, publish nothing.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO=${GITHUB_REPOSITORY:-futureissustainable/livae}
DRY=0; [ "${1:-}" = "--dry-run" ] && DRY=1
# The same numbers the programs carry (crates/livae-core/build.rs).
COMMIT=$(git rev-parse HEAD)
BUILD=$(git rev-list --count HEAD)
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="v$VERSION-build.$BUILD"
[ "$(git rev-parse --is-shallow-repository)" = false ] || { echo "needs the whole history (fetch-depth: 0)"; exit 1; }
LAST=$(git describe --tags --abbrev=0 --match 'v*')
if [ $DRY = 0 ]; then
  LAST=$(gh release view -R "$REPO" --json tagName --jq .tagName)
  [ "$(git ls-remote origin refs/heads/main | cut -f1)" = "$COMMIT" ] || { echo "main has moved on; the newer push publishes"; exit 0; }
  # A push that leaves the apps as they were (README, the add-on, CI) is no new version to anyone. build-mac.sh is
  # in the list: it writes the Mac app's Info.plist and what goes in its bundle.
  if git diff --quiet "$LAST" HEAD -- crates assets/fonts assets/lucide assets/Livae.icns assets/livae.ico Cargo.toml Cargo.lock scripts/build-mac.sh; then
    echo "the apps are the same as in $LAST"; exit 0
  fi
fi
asset() { # file name in dist/: its address, SHA-256 and size
  jq -n --arg url "https://github.com/$REPO/releases/download/$TAG/$1" --arg sha "$(sha256sum "dist/$1" | cut -d' ' -f1)" \
    --argjson size "$(stat -c %s "dist/$1")" '{url: $url, sha256: $sha, size: $size}'
}
MAC=$(asset "Livae-$VERSION-macos-apple-silicon.zip")
WIN=$(asset "Livae-$VERSION-windows-x64.zip")
{
  git log --no-merges --format='- %s' -n 30 "$LAST..HEAD"
  printf '\nmacOS 15 or later on Apple silicon, Windows 10 and 11. An installed Livae offers this version by itself.\n'
  printf 'New here? The [README](https://github.com/%s#install) shows what to click.\n' "$REPO"
} > dist/notes.md
jq -n --arg version "$VERSION" --argjson build "$BUILD" --arg commit "$COMMIT" --arg date "$(date -u +%F)" \
  --arg page "https://github.com/$REPO/releases/tag/$TAG" --rawfile notes dist/notes.md --argjson mac "$MAC" --argjson win "$WIN" \
  '{version: $version, build: $build, commit: $commit, date: $date, page: $page, notes: $notes,
    assets: {"macos-aarch64": $mac, "windows-x86_64": $win}}' > dist/latest.json
[ $DRY = 1 ] && { cat dist/latest.json; exit 0; }
gh release create "$TAG" -R "$REPO" --target "$COMMIT" --title "Livae $VERSION ($BUILD)" --notes-file dist/notes.md --latest \
  dist/latest.json "dist/Livae-$VERSION-macos-apple-silicon.zip" "dist/Livae-$VERSION-windows-x64.zip" dist/*.xpi
