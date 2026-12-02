#!/bin/sh
# Stage-1 version bump helper. Rewrites the four files that pin the
# release version (Cargo.toml, Cargo.lock via cargo update, the
# scripts/install.sh VERSION line, and the README tag pins), prints
# the resulting diff, and commits NOTHING. release.sh gate 3 stays the
# authority on version skew; this script only mechanizes the edit and
# is deliberately not wired into release.sh or check.sh. Run by hand:
#   scripts/bump_version.sh 0.11.0
set -eu

[ "$#" -eq 1 ] || { echo "usage: scripts/bump_version.sh NEW_VERSION (bare, e.g. 0.11.0)" >&2; exit 2; }
NEW=$1
echo "$NEW" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' \
    || { echo "refusing: \"$NEW\" is not a bare MAJOR.MINOR.PATCH version" >&2; exit 2; }

cd "$(dirname "$0")/.."

[ -z "$(git status --porcelain)" ] \
    || { echo "refusing: working tree is not clean" >&2; exit 1; }

OLD=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
[ -n "$OLD" ] || { echo "cannot read the current version from Cargo.toml" >&2; exit 1; }
[ "$OLD" != "$NEW" ] || { echo "refusing: already at version $NEW" >&2; exit 1; }

INST=$(sed -n 's/^VERSION=//p' scripts/install.sh)
[ "$INST" = "$OLD" ] \
    || { echo "refusing: scripts/install.sh VERSION=$INST but Cargo.toml says $OLD; fix the skew first" >&2; exit 1; }

# A pin line names the release itself: a tag in a URL path (/v$OLD/), an
# asset name (temur-v$OLD-...), or the binary size sentence. Any other line
# naming v$OLD is a record (e.g. "measured <date> on the v$OLD binary") and
# keeps its version.
OLD_RE=$(printf '%s' "$OLD" | sed 's/\./\\./g')
PIN_RE="/v$OLD_RE/|temur-v$OLD_RE-|The v$OLD_RE binaries"
PINS=$(grep -cE "$PIN_RE" README.md) \
    || { echo "refusing: no v$OLD tag pins found in README.md" >&2; exit 1; }

echo "bump $OLD -> $NEW (README carries $PINS v$OLD pin lines)"

sed -i "s/^version = \"$OLD\"\$/version = \"$NEW\"/" Cargo.toml
cargo update -p temur --offline
sed -i "s/^VERSION=$OLD\$/VERSION=$NEW/" scripts/install.sh
sed -i -E "\\#$PIN_RE#s/v$OLD_RE/v$NEW/g" README.md

LEFT=$(grep -cE "$PIN_RE" README.md || true)
[ "$LEFT" -eq 0 ] \
    || echo "WARNING: $LEFT v$OLD pin lines remain in README.md, inspect them" >&2
if grep -q "v$OLD_RE" README.md; then
    echo "left as is (not pin lines; records keep their version):"
    grep -n "v$OLD_RE" README.md | sed 's/^/  README.md:/'
    # A reworded size sentence is not caught by PIN_RE: warn about any
    # line still naming v$OLD beside the size sentence's words. Warning
    # only; the line is not rewritten and the exit status is unchanged.
    grep -nE "v$OLD_RE" README.md | grep -E 'binaries|bytes on' | cut -d: -f1 | while read -r n; do
        echo "WARNING: README.md:$n names v$OLD beside size wording but is not a pin line; if it is the size sentence, update it by hand" >&2
    done
fi

git --no-pager diff --stat
git --no-pager diff
echo "== staged nothing, committed nothing: review the diff above, then commit it as the stage-1 bump =="
