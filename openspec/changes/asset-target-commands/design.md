# Design: Asset target step limits and command environment

## Decisions

1. **`process::with_env` sets a target's variables on every command `build_all` starts.**
   `ver release asset` resolves each target's `env` once in the plan, and `build_all` runs the whole target inside `process::with_env`.
   A thread-local list stores the variables, `apply_env` sets them after removing the credentials, and a drop guard restores the outer list when the build returns or unwinds.
   The variables therefore reach `xcodebuild`, `pkgbuild`, `notarytool` and `codesign` as well as `prepare` and `build`, with no change to the signing and packaging code.
   - *Alternative considered*: pass a per-target `Commands` value to every signing, packaging, and verification function.
     It lost because it changed about 200 lines of macOS-only code that Linux CI cannot run, since notarization reads its credentials from the process environment, and the pull request coverage gate needs 85% of changed lines covered.
   - *Alternative considered*: set the variables only on `prepare` and `build`.
     It lost because `DEVELOPER_DIR` must also select the `xcodebuild` and `stapler` that verctl itself starts.
   - *Alternative considered*: set the variables on the `ver` process with `std::env::set_var`.
     It lost because `set_var` is unsafe in edition 2024 and would leak into later targets of the same process.
2. **Credentials stay stripped first, and the load refuses them in `env`.**
   `process::is_credential` reads the same list `apply_env` removes, so the two cannot drift.
   - *Alternative considered*: let `env` override a stripped credential.
     It lost because a config file would then decide which child receives a release token.
3. **The step limit is a validated `StepTimeout` with an 80-minute ceiling, and `StepTimeout::job_minutes` alone derives the job limit.**
   The job limit is four step limits (`prepare`, `build`, and the Xcode archive and export) plus 30 minutes for setup and notarization.
   80 keeps the job within the 360 minutes GitHub allows a hosted job.
   The plan maps each target to its limit, and `pending` writes `job_timeout_minutes` from that map as it writes `macos_signing`.
   - *Alternative considered*: keep the 45-minute job limit fixed.
     It lost because a step limit above about 20 minutes would then be cut off by the job limit.
   - *Alternative considered*: a separate `job_timeout_minutes` key.
     It lost because a second key adds a way to declare a job shorter than its own steps.
4. **Override and disable paths.**
   Omitting `timeout_minutes` keeps 15 minutes per step and 90 per job, and omitting `env` adds no variable.
   Vendored builds keep the fixed 15-minute limit, since they declare no per-target settings.
