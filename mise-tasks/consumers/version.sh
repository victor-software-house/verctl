#!/bin/sh
#MISE description="Resolve the release the consumer check installs"
# A finished Self-release run names its commit, and the check takes the
# release whose tag points at it. A run that released nothing writes an empty
# tag, so the plan stops.
# A dispatch names a version, or none for the latest release.
# The latest release includes prereleases.
# The tag is v followed by the version, as verctl names it.
set -eu

tag=
if [ -n "${HEAD_SHA:-}" ]; then
  tag=$(git ls-remote --tags "https://github.com/$GH_REPO" |
    awk -v sha="$HEAD_SHA" '$1 == sha { sub("^refs/tags/", "", $2); sub("\\^\\{\\}$", "", $2); print $2; exit }')
  if [ -z "$tag" ]; then
    echo "✔ no release points at $HEAD_SHA, so there is nothing to check"
    printf 'tag=\n' >>"$GITHUB_OUTPUT"
    exit 0
  fi
elif [ -n "${VERSION_INPUT:-}" ]; then
  tag=v${VERSION_INPUT#v}
else
  tag=$(gh release list --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName')
fi
if [ -z "$tag" ]; then
  echo "✘ the repository has no published release" >&2
  exit 1
fi
if [ "$(gh release view "$tag" --json isDraft --jq .isDraft)" != false ]; then
  echo "✘ $tag is not a published release" >&2
  exit 1
fi

printf 'tag=%s\nversion=%s\n' "$tag" "${tag#v}" >>"$GITHUB_OUTPUT"
echo "✔ checking $tag"
