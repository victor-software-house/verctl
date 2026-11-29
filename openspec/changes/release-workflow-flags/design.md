# Design

## 1. `--min-version` is a flag

The workflow passes the minimum as `--min-version`, never as `VERCTL_MIN_VERSION`.
A verctl that predates the option fails on an unknown flag, while it would ignore an unknown variable and run.
ctl-core's `env_prefix` still binds `VERCTL_MIN_VERSION`, as it binds every visible long option.
Only `hide = true` leaves an option unbound, and it also drops the option from help.

The option is global, so it follows the verb: `status --min-version 0.8.6-rc.15`.
`execute` checks it with the `semver` crate before any verb runs, so a candidate orders below its stable release.

Alternative: keep the `sort -V` shell check. It lost because the policy allows one command per step, and the comparison belongs to the tool.

## 2. `status` writes the values later jobs read

`verctl-version` and `mise-ignored-config-paths` are written beside the release outputs, only without `--vendored`.
A vendored plan keeps its contract of `has_assets`, `tag` and `matrix` alone, so `--mise-ignored-config-paths` conflicts with `--vendored`.

The path check is a clap value parser beside `variable_name`, with the messages the shell check printed.
It is stricter than the shell on one point: `IFS=: read -ra` dropped a trailing empty entry, so `a:` passed, and now fails.
A value with a carriage return fails as well as one with a newline.
Absent, nothing is written, and an empty variable is unset, as for every `VERCTL_*` variable.

Alternative: an organization action input. It lost because the check would move into a composite step the policy does not read.

## 3. `--prebuilt-self` packs the running verctl

`build.rs` exports Cargo's `TARGET` as `BUILD_TARGET`, so the triple is the one the binary was compiled for, instead of the runner's host triple.
`release asset --prebuilt-self` passes `std::env::current_exe()` and that triple to `assets::prebuilt_for`.
A target of the same triple packs the binary; every other target compiles with its own `prepare` and `build`.

It refuses unless `CARGO_PKG_VERSION` equals the version the plan releases.
So the verctl an earlier release installed never ships as the new tarball.

The disable path is the flag's absence, or `VERCTL_PREBUILT_SELF=false`, which clap reads as off.

Alternative: keep `--prebuilt <path>` with `--prebuilt-triple`. It lost because the workflow had to infer the triple in a shell step, and only `release.yml` used either flag.
