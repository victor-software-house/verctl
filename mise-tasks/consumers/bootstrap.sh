#!/bin/sh
#MISE description="Install mise in an Alpine container, where no JavaScript action runs on arm64"
# The mise action is a JavaScript action, and GitHub runs none in an Alpine
# container on an arm64 runner.
# So a container job fetches the commit itself and runs this file with sh,
# because mise is not installed yet.
# The tarball must match the checksum in the release's SHASUMS256.txt.
#
# Set MISE_VERSION to the mise release, such as 2026.11.15.
set -eu

case "$(uname -m)" in
  x86_64) arch=x64 ;;
  aarch64) arch=arm64 ;;
  *)
    echo "✘ no mise build for $(uname -m)" >&2
    exit 1
    ;;
esac
asset=mise-v$MISE_VERSION-linux-$arch-musl.tar.gz
base=https://github.com/jdx/mise/releases/download/v$MISE_VERSION

download=$(mktemp -d)
trap 'rm -rf "$download"' EXIT
curl -fsSL -o "$download/$asset" "$base/$asset"
curl -fsSL -o "$download/SHASUMS256.txt" "$base/SHASUMS256.txt"
cd "$download"
grep "  ./$asset\$" SHASUMS256.txt | sha256sum -c -

mkdir -p "$HOME/.local"
tar -xzf "$asset" -C "$HOME/.local" --strip-components=1
echo "$HOME/.local/bin" >>"$GITHUB_PATH"
