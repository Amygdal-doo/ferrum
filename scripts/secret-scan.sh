#!/usr/bin/env bash
# Local secret scan (replaces the GitHub `secret-scan` workflow, AMY-222 / AMY-260).
# Scans only the commits on this branch that are not on the base branch, with
# the pinned gitleaks image, through Colima. Output is redacted.
#
#   scripts/secret-scan.sh            # commits not on origin/<default branch>
#   BASE=origin/dev scripts/secret-scan.sh
#   RANGE="abc123..HEAD" scripts/secret-scan.sh
#
# False positive (test fixture)? Add `gitleaks:allow` as a comment on that line.
set -euo pipefail

# Docker only through Colima (never Docker Desktop).
if [ -z "${DOCKER_HOST:-}" ]; then
  export DOCKER_HOST="unix:///Users/$(id -un)/.colima/default/docker.sock"
fi
IMAGE=ghcr.io/gitleaks/gitleaks:v8.28.0
ROOT=$(git rev-parse --show-toplevel)
cd "$ROOT"

if [ -z "${RANGE:-}" ]; then
  git fetch -q origin 2>/dev/null || true
  if [ -z "${BASE:-}" ]; then
    # The closest of origin/dev and origin/main (fewest commits of ours not on it).
    best=""; bestn=""
    for b in origin/dev origin/main origin/master; do
      git rev-parse -q --verify "$b" >/dev/null || continue
      n=$(git rev-list --count "$b..HEAD" 2>/dev/null || echo 999999)
      if [ -z "$bestn" ] || [ "$n" -lt "$bestn" ]; then best=$b; bestn=$n; fi
    done
    BASE=${best:-origin/main}
  fi
  mb=$(git merge-base "$BASE" HEAD 2>/dev/null || true)
  if [ -n "$mb" ] && [ "$mb" != "$(git rev-parse HEAD)" ]; then RANGE="$mb..HEAD"; else RANGE=""; fi
fi

run_gitleaks() {
  docker run --rm --network none \
    -e GIT_CONFIG_COUNT=1 -e GIT_CONFIG_KEY_0=safe.directory -e GIT_CONFIG_VALUE_0='*' \
    -v "$ROOT:/repo:ro" -w /repo "$IMAGE" \
    git /repo --redact --no-banner -v --exit-code 1 "$@"
}
docker image inspect "$IMAGE" >/dev/null 2>&1 || docker pull -q "$IMAGE" >/dev/null

# Uncommitted changes (staged and not staged) are scanned too.
for mode in --pre-commit --staged; do
  if ! out=$(run_gitleaks --pre-commit $( [ "$mode" = --staged ] && echo --staged ) 2>&1); then
    echo "$out"; echo "secret-scan: FAILED (secret in uncommitted changes; values are redacted)"; exit 1
  fi
done
echo "secret-scan: uncommitted changes OK"

if [ -z "$RANGE" ]; then
  echo "secret-scan: OK, no commits ahead of ${BASE:-the base branch}"
  exit 0
fi

expected=$(git rev-list --count --no-merges $RANGE)
echo "secret-scan: $RANGE ($expected commits without merges)"
log=$(mktemp)
trap 'rm -f "$log"' EXIT
set +e
run_gitleaks --log-opts="$RANGE" >"$log" 2>&1
rc=$?
set -e
cat "$log"
if [ "$rc" -ne 0 ]; then echo "secret-scan: FAILED (gitleaks found a secret or failed; values are redacted)"; exit "$rc"; fi
if grep -q '\[git\] fatal' "$log"; then echo "secret-scan: FAILED (git failed inside gitleaks)"; exit 2; fi
scanned=$(grep -oE '[0-9]+ commits scanned' "$log" | grep -oE '^[0-9]+' | tail -1)
if [ "$expected" -gt 0 ] && [ "${scanned:-0}" -eq 0 ]; then
  echo "secret-scan: FAILED (scanned 0 of $expected commits, scan is not valid)"; exit 2
fi
echo "secret-scan: OK, no new secrets in $RANGE"
