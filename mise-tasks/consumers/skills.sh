#!/bin/sh
#MISE description="The installed release lists its skill and contains its usage spec"
set -eu

tool=packslip:github.com/victor-software-house/verctl
project=${CONSUMER_DIR:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/consumer}
cd "$project"

skills=$(mise skills ls)
printf '%s\n' "$skills"
printf '%s\n' "$skills" | grep -q '^verctl ' || {
  echo "✘ mise skills ls lists no verctl skill" >&2
  exit 1
}

spec=$(mise where "$tool")/share/usage/ver.kdl
[ -f "$spec" ] || {
  echo "✘ the installed tree has no $spec" >&2
  exit 1
}
skill=$(mise where "$tool")/share/skills/verctl/SKILL.md
[ -f "$skill" ] || {
  echo "✘ the installed tree has no $skill" >&2
  exit 1
}
echo "✔ the skill is listed and $spec + $skill exist"
