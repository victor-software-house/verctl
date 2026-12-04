---
verctl: patch
---

Add built-in `linux-arm64`, `linux-x64-musl`, and `linux-arm64-musl` asset targets and wire `victor-software-house/actions/musl-tools` into `release.yml`.

- `linux-arm64` defaults to `ubuntu-26.04-arm` and `aarch64-unknown-linux-gnu`.
- `linux-x64-musl` defaults to `ubuntu-26.04` and `x86_64-unknown-linux-musl`.
- `linux-arm64-musl` defaults to `ubuntu-26.04-arm` and `aarch64-unknown-linux-musl`.
- Built-in `linux-x64-musl` and `linux-arm64-musl` default to `{bin}_{version}_{os}_{arch}_musl.tar.gz`, or `_musl.zip` for `format: zip`, so they do not clash with glibc targets on the same os and arch while existing custom musl targets keep their archive names.
- `.github/workflows/release.yml` calls `victor-software-house/actions/musl-tools` on Linux `-musl` legs to prepare the musl C toolchain and export `CC_<triple>` before running `verctl release asset`.
