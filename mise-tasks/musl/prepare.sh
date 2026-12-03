#!/usr/bin/env bash
#MISE description="Add the Rust target and the C compiler a musl release build needs"
#USAGE arg "<triple>" help="The musl Rust target triple, such as x86_64-unknown-linux-musl"
# aws-lc-sys and ring compile C, so a musl target needs a musl C compiler:
# musl-tools installs musl-gcc on an Ubuntu runner. A host that already has
# musl-gcc on its PATH needs no install.
set -euo pipefail

# shellcheck disable=SC2154 # mise populates usage_triple from #USAGE
rustup target add "${usage_triple}"
if ! command -v musl-gcc > /dev/null; then
  sudo apt-get update --quiet
  sudo apt-get install --yes --quiet --no-install-recommends musl-tools
fi
