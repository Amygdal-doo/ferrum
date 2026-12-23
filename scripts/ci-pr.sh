#!/usr/bin/env bash
# Check a pull request locally and post the result on it (AMY-260).
# Replaces "CI green" on GitHub: run this before merging; the PR gets a comment
# with GREEN/RED, the commit checked and the summary lines.
#
#   scripts/ci-pr.sh 73              # check PR #73 and comment on it
#   NO_COMMENT=1 scripts/ci-pr.sh 73 # check only, print the result
#
# The PR head is checked out in a temporary clone (your working copy is not
# touched). The checks are this checkout's scripts/ci-local.sh and
# scripts/secret-scan.sh, copied over the PR's own copies, so a PR cannot
# weaken its own check. Extra environment (e.g. SKIP_E2E=1) is passed through.
# Needs: gh (logged in), and whatever scripts/ci-local.sh needs.
set -euo pipefail

[ $# -eq 1 ] && [[ "$1" =~ ^[0-9]+$ ]] || { echo "usage: $0 <pr-number>" >&2; exit 2; }
N=$1
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

REPO=$(gh repo view --json nameWithOwner -q .nameWithOwner)
read -r HEAD_SHA BASE STATE < <(gh pr view "$N" --json headRefOid,baseRefName,state -q '"\(.headRefOid) \(.baseRefName) \(.state)"')
[ "$STATE" = "OPEN" ] || echo "note: PR #$N is $STATE"
echo "PR #$N on $REPO: head $HEAD_SHA, base $BASE"

git fetch -q origin "+pull/$N/head:refs/ci-pr/$N" "+refs/heads/$BASE:refs/remotes/origin/$BASE"
[ "$(git rev-parse "refs/ci-pr/$N")" = "$HEAD_SHA" ] || { echo "fetched head differs from the PR head; retry" >&2; exit 1; }
MB=$(git merge-base "refs/remotes/origin/$BASE" "refs/ci-pr/$N")

# Under the home folder: Colima only shares the home folder with containers.
mkdir -p "/Users/$(id -un)/.cache"
TMP=$(mktemp -d "/Users/$(id -un)/.cache/ci-pr.XXXXXX")
trap 'rm -rf "$TMP"' EXIT
git clone -q --no-checkout "$ROOT" "$TMP/repo"
git -C "$TMP/repo" fetch -q "$ROOT" "+refs/ci-pr/$N:refs/heads/ci-pr-$N"
git -C "$TMP/repo" checkout -q "ci-pr-$N"
mkdir -p "$TMP/repo/scripts"
cp "$ROOT/scripts/ci-local.sh" "$ROOT/scripts/secret-scan.sh" "$TMP/repo/scripts/"
# Uncommitted changes in the temp clone are only these script copies.
git -C "$TMP/repo" update-index --assume-unchanged scripts/ci-local.sh scripts/secret-scan.sh 2>/dev/null || true

LOG="$TMP/ci.log"
set +e
(cd "$TMP/repo" && RANGE="$MB..$HEAD_SHA" scripts/ci-local.sh) 2>&1 | tee "$LOG"
rc=${PIPESTATUS[0]}
set -e

result=$(grep -E '^ci-local: ' "$LOG" | tail -1)
[ -n "$result" ] || result="ci-local: RED (no result line, exit $rc)"
summary=$(grep -E '^(PASS|FAIL|SKIP) |^==== |^Tests:|^Test Suites:|passed|failed|ℹ (tests|pass|fail)|test result:|^ci-local: |^secret-scan: ' "$LOG" | grep -vE '^\s*[✓✔]' | tail -40)
echo
echo "$result (PR #$N @ ${HEAD_SHA:0:7})"

if [ -z "${NO_COMMENT:-}" ]; then
  body="$TMP/comment.md"
  {
    echo "**Local CI** (\`scripts/ci-pr.sh $N\`, AMY-260): **$result**"
    echo
    echo "- commit: \`$HEAD_SHA\` (base \`$BASE\`)"
    echo "- run on: $(hostname -s), $(date -u '+%Y-%m-%d %H:%M UTC')"
    echo
    echo '```'
    echo "$summary"
    if [ "$rc" -ne 0 ]; then echo "---- last 30 lines ----"; tail -30 "$LOG"; fi
    echo '```'
  } > "$body"
  gh pr comment "$N" --body-file "$body" >/dev/null && echo "commented on PR #$N"
fi
exit "$rc"
