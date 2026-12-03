#!/usr/bin/env bash
#MISE description="Build the release binary for a musl triple with musl-gcc as its C compiler"
#USAGE arg "<triple>" help="The musl Rust target triple, such as x86_64-unknown-linux-musl"
# cc-rs reads CC_<triple with underscores> before any other compiler setting,
# so the build scripts of aws-lc-sys and ring compile with musl-gcc.
set -euo pipefail

# shellcheck disable=SC2154 # mise populates usage_triple from #USAGE
cc_variable="CC_${usage_triple//-/_}"
export "${cc_variable}=musl-gcc"
exec cargo build --release --locked --target "${usage_triple}"
