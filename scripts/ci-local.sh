#!/usr/bin/env bash
# Local CI (AMY-260): the checks from CONTRIBUTING.md, run on this Mac instead
# of GitHub Actions: secret scan, cargo fmt, clippy (cargo lint), tests, licences.
#
#   scripts/ci-local.sh
#   SKIP_TESTS=1 scripts/ci-local.sh   # fmt + clippy + licences only
#
# Every check runs even if an earlier one fails; the run is red if any failed.
# Needs: rustup/cargo (~/.cargo/bin), Colima running (secret scan only).
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
# rustup/cargo from the user's home, even when HOME points elsewhere.
U_HOME="/Users/$(id -un)"
[ -z "${RUSTUP_HOME:-}" ] && [ -d "$U_HOME/.rustup" ] && export RUSTUP_HOME="$U_HOME/.rustup"
[ -z "${CARGO_HOME:-}" ] && [ -d "$U_HOME/.cargo" ] && export CARGO_HOME="$U_HOME/.cargo"
export PATH="$PATH:$U_HOME/.cargo/bin"
step() { printf '\n==== %s ====\n' "$*"; }
failed=""

step "secret scan";   scripts/secret-scan.sh        || failed="$failed secret-scan"
step "cargo fmt";     cargo fmt --all --check       || failed="$failed fmt"
step "cargo lint";    cargo lint                    || failed="$failed clippy"
if [ -z "${SKIP_TESTS:-}" ]; then
  step "cargo test";  cargo test --workspace        || failed="$failed test"
fi
step "licences";      scripts/check-licenses.sh     || failed="$failed licences"

if [ -n "$failed" ]; then echo; echo "ci-local: RED (failed:$failed)"; exit 1; fi
printf '\nci-local: GREEN\n'
