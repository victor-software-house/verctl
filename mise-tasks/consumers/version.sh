#!/bin/sh
#MISE description="Resolve the release the consumer check installs"
# A release event names the tag.
# A dispatch names a version, or none for the latest release.
# The latest release includes prereleases.
# The tag is v followed by the version, as verctl names it.
set -eu

tag=${RELEASE_TAG:-}
if [ -z "$tag" ] && [ -n "${VERSION_INPUT:-}" ]; then
  tag=v${VERSION_INPUT#v}
fi
if [ -z "$tag" ]; then
  tag=$(gh release list --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName')
fi
if [ -z "$tag" ]; then
  echo "✘ the repository has no published release" >&2
  exit 1
fi

printf 'tag=%s\nversion=%s\n' "$tag" "${tag#v}" >>"$GITHUB_OUTPUT"
echo "✔ checking $tag"
