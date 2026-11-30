#!/bin/sh
#MISE description="Resolve the release the consumer check installs"
# A finished Self-release run names when it started and ended, and the check
# takes the newest release published between the two. Self-release runs one at
# a time, so no other run publishes in that window. One run publishes every unreleased version
# commit, and the newest is the one a consumer installs. A run that published
# nothing writes an empty tag, so the plan stops.
# A dispatch names a version, or none for the latest release.
# The latest release includes prereleases.
# The tag is v followed by the version, as verctl names it.
set -eu

tag=
if [ -n "${RUN_STARTED_AT:-}" ]; then
  tag=$(gh release list --exclude-drafts --limit 20 --json tagName,publishedAt \
    --jq "[.[] | select(.publishedAt >= \"$RUN_STARTED_AT\" and .publishedAt <= \"$RUN_UPDATED_AT\")] | sort_by(.publishedAt) | last | .tagName // empty")
  if [ -z "$tag" ]; then
    echo "✔ no release was published from $RUN_STARTED_AT to $RUN_UPDATED_AT, so there is nothing to check"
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
