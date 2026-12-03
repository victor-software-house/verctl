#!/bin/sh
#MISE description="Install and lock a verctl release with mise in an empty project"
# The project is empty, so only the release decides what mise installs.
# allow-nested-mise: fixture probe installs and executes the release in an empty directory.
#
# VERSION is the release version.
# PLATFORMS is the comma-separated mise platforms of every declared target.
# TARGET_ARCH is the runner's architecture.
# LIBC is the libc this runner needs: gnu or musl, and none off Linux.
set -eu

tool=packslip:github.com/victor-software-house/verctl
project=${CONSUMER_DIR:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/consumer}

fail() {
  echo "✘ $1" >&2
  exit 1
}

case "$(uname -m)" in
  x86_64 | amd64) host=x64 ;;
  arm64 | aarch64) host=arm64 ;;
  *) host=$(uname -m) ;;
esac
[ "$host" = "$TARGET_ARCH" ] || fail "the runner is $host and the target is $TARGET_ARCH, so nothing here runs it natively"

rm -rf "$project"
mkdir -p "$project"
cd "$project"

mise use "$tool@$VERSION"
MISE_LOCKFILE=1 mise lock --platform "$PLATFORMS"

for platform in $(printf '%s' "$PLATFORMS" | tr , ' '); do
  grep -F -q "\"platforms.$platform\"]" mise.lock || fail "mise.lock lists no $platform entry"
done
echo "✔ mise.lock lists $PLATFORMS"

printed_version=$(mise exec -- verctl --version)
case "$printed_version" in
  *"$VERSION"*) echo "✔ $printed_version" ;;
  *) fail "verctl --version printed '$printed_version', not $VERSION" ;;
esac

if [ "$LIBC" = none ]; then
  exit 0
fi
binary=$(mise which verctl)
interpreter=$(readelf -lW "$binary" | sed -n 's/.*Requesting program interpreter: \(.*\)\]/\1/p')
case "$LIBC:$interpreter" in
  gnu:*/ld-linux* | musl: | musl:*/ld-musl*) echo "✔ the installed tarball is $LIBC: interpreter '$interpreter'" ;;
  *) fail "the host needs $LIBC, and the installed binary's interpreter is '$interpreter'" ;;
esac
