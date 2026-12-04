---
verctl: patch
---

Add built-in `linux-arm64`, `linux-x64-musl`, and `linux-arm64-musl` asset targets with built-in musl recipes.

- `linux-arm64` defaults to `ubuntu-26.04-arm` and `aarch64-unknown-linux-gnu`.
- `linux-x64-musl` defaults to `ubuntu-26.04` and `x86_64-unknown-linux-musl`.
- `linux-arm64-musl` defaults to `ubuntu-26.04-arm` and `aarch64-unknown-linux-musl`.
- Musl triples default to `{bin}_{version}_{os}_{arch}_musl.tar.gz`, or `_musl.zip` for `format: zip`, so they do not clash with glibc targets on the same os and arch.
- Stock Rust builds for `-musl` triples install `musl-tools` when `musl-gcc` is absent from `PATH` and set `CC_<triple>=musl-gcc` unless overridden.
