#!/bin/sh
#MISE description="Plan one consumer job per target the release declares"
# The released verctl reads the asset plan of the release's own .ctl/ver.yaml.
# So the matrix is what that release declares, and no list here repeats it.
#
# A job's mise platform comes from its target.
# darwin is macos, and a triple that ends in musl adds -musl.
# A musl target runs in Alpine on the runner the plan gives the target.
# So mise there picks the musl tarball.
# A target that is neither linux nor darwin has no runner to run it natively.
#
# VERSION is the release version, and RELEASE_DIR a checkout of its tag.
set -eu

tool=packslip:github.com/victor-software-house/verctl
alpine=alpine:3.24

project=$(mktemp -d)
trap 'rm -rf "$project"' EXIT
cd "$project"
mise use "$tool@$VERSION"
verctl=$(mise which verctl)

cd "$RELEASE_DIR"
plan=$("$verctl" status --format json)

printf '%s' "$plan" |
  jq -r '.assets.matrix.include[] | select(.os != "linux" and .os != "darwin") | "::notice::\(.id) runs on \(.os), and no runner runs it natively"'

platforms=$(printf '%s' "$plan" | jq -r '
  .assets.matrix.include
  | map((if .os == "darwin" then "macos" else .os end) + "-" + .arch + (if (.triple | endswith("-musl")) then "-musl" else "" end))
  | join(",")')
matrix=$(printf '%s' "$plan" | jq -c --arg alpine "$alpine" '
  def musl: .triple | endswith("-musl");
  {include: [
    .assets.matrix.include[]
    | select(.os == "linux" or .os == "darwin")
    | {
        id,
        labels,
        arch,
        platform: ((if .os == "darwin" then "macos" else .os end) + "-" + .arch + (if musl then "-musl" else "" end)),
        libc: (if .os == "darwin" then "none" elif musl then "musl" else "gnu" end)
      }
      + (if musl then {container: $alpine} else {} end)
  ]}')

if [ -z "$platforms" ]; then
  echo "✘ the release declares no asset targets" >&2
  exit 1
fi

printf 'platforms=%s\nmatrix=%s\n' "$platforms" "$matrix" >>"$GITHUB_OUTPUT"
printf '%s' "$matrix" | jq .
