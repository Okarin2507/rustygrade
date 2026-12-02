#!/bin/sh
# Installs the GitHub Actions build of the current commit instead of building a release locally
# (target/release is ~3 GB). Needs the GitHub CLI (`gh`) signed in.
#   packaging/linux/install-from-ci.sh          reuse a successful run for HEAD, or start a quick one
#   packaging/linux/install-from-ci.sh --full   start a run with tests and clippy if none exists
# HEAD must already be pushed to main.
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$HERE/../.." && pwd)
cd "$ROOT"

WORKFLOW=rust.yml
# Explicit repo: this checkout also has an `upstream` remote that gh may pick by default.
REPO=$(git remote get-url origin | sed -E 's#^(https://github\.com/|git@github\.com:)##; s#\.git$##')
ARTIFACT=rustygrade-linux-x64
QUICK=true
[ "${1:-}" = "--full" ] && QUICK=false

SHA=$(git rev-parse HEAD)
git fetch -q origin main
if ! git merge-base --is-ancestor "$SHA" origin/main; then
  echo "HEAD ($SHA) is not on origin/main: push it first." >&2
  exit 1
fi

run_for_sha() {
  gh run list -R "$REPO" --workflow "$WORKFLOW" --commit "$SHA" --limit 20 \
    --json databaseId,status,conclusion \
    --jq "[.[] | select($1)][0].databaseId // empty"
}

# A finished successful run, or one still in progress, for this commit. A push only just made
# needs a few seconds before its run is listed, so look for up to ~30 s before starting another.
RUN=""
for _ in 1 2 3 4 5 6 7 8 9 10; do
  RUN=$(run_for_sha '.conclusion == "success"')
  [ -n "$RUN" ] || RUN=$(run_for_sha '.status != "completed"')
  [ -n "$RUN" ] && break
  sleep 3
done
if [ -z "$RUN" ]; then
  echo "No CI run for $SHA yet: starting one (quick=$QUICK)."
  gh workflow run -R "$REPO" "$WORKFLOW" --ref main -f quick="$QUICK"
  # The dispatched run builds origin/main, which must be this commit.
  [ "$(git rev-parse origin/main)" = "$SHA" ] || { echo "origin/main moved past HEAD; check out main and retry." >&2; exit 1; }
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    sleep 3
    RUN=$(run_for_sha '.status != "completed"')
    [ -n "$RUN" ] && break
  done
  [ -n "$RUN" ] || { echo "could not find the dispatched run" >&2; exit 1; }
fi

echo "Waiting for run $RUN ..."
gh run watch -R "$REPO" "$RUN" --exit-status --interval 20 >/dev/null

TMP=$(mktemp -d "${TMPDIR:-/tmp}/rustygrade-ci.XXXXXX")
trap 'rm -rf "$TMP"' EXIT
gh run download -R "$REPO" "$RUN" --name "$ARTIFACT" --dir "$TMP"
TARBALL=$(find "$TMP" -maxdepth 1 -name 'rustygrade-*-linux-*.tar.gz' | head -n 1)
[ -n "$TARBALL" ] || { echo "artifact has no tarball" >&2; exit 1; }
tar -C "$TMP" -xzf "$TARBALL"
DIR=$(find "$TMP" -mindepth 1 -maxdepth 1 -type d -name 'rustygrade-*' | head -n 1)
"$DIR/install.sh"
echo "Installed $(basename "$TARBALL") from CI run $RUN."
