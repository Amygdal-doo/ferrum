#!/usr/bin/env bash
# Tags a Ferrum app release: scripts/release.sh <app-id> <version> [-m "notes"]
# Creates the annotated tag `<app-id>-v<version>` locally. The release itself is
# built and published from this Mac with scripts/release-local.sh (GitHub
# Actions are off since AMY-260). This script never pushes.
set -euo pipefail

usage() {
  echo "usage: $0 <editor|vibe|system|api|git|data|term|kit|dock|ports|env|launcher> <semver> [-m \"release notes\"]" >&2
  exit 2
}

[ $# -ge 2 ] || usage
app="$1"
version="$2"
shift 2
notes=""
while [ $# -gt 0 ]; do
  case "$1" in
    -m) [ $# -ge 2 ] || usage; notes="$2"; shift 2 ;;
    *) usage ;;
  esac
done

case "$app" in
  editor|vibe|system|api|git|data|term|kit|dock|ports|env|launcher) ;;
  ide)
    echo "error: the Zed-based Ferrum IDE ('ide') is no longer released; FerrumIDE ('editor') is the suite's code editor" >&2
    exit 2 ;;
  toolbox)
    echo "error: toolbox-v* tags are only the bridge for Ferrum Toolbox 0.5.0; release 'launcher' and see launcher/README.md" >&2
    exit 2 ;;
  *) echo "error: unknown app id '$app'" >&2; usage ;;
esac

if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  echo "error: '$version' is not a semver version (e.g. 1.2.3 or 1.2.3-beta.1)" >&2
  exit 1
fi

cd "$(git rev-parse --show-toplevel)"
if [ -n "$(git status --porcelain)" ]; then
  echo "error: the working tree has uncommitted changes; commit or stash them first" >&2
  exit 1
fi

tag="${app}-v${version}"
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  echo "error: tag $tag already exists" >&2
  exit 1
fi

[ -n "$notes" ] || notes="$tag"
git tag -a "$tag" -m "$notes"
echo "Created tag $tag at $(git rev-parse --short HEAD)."
echo "Publish it with:"
echo "  git push origin $tag"
