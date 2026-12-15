# Design: Asset target step limits and command environment

## Decisions

1. **One `Commands` value per target starts every command of that target.**
   `ver release asset` resolves each target's `env` and step limit once in the plan, and the staging, signing, packaging and verification code runs its commands through that value.
   A target's variables therefore reach `xcodebuild`, `pkgbuild`, `notarytool` and `codesign` as well as `prepare` and `build`.
   - *Alternative considered*: set the variables only on `prepare` and `build`.
     It lost because `DEVELOPER_DIR` must also select the `xcodebuild` and `stapler` that verctl itself starts.
   - *Alternative considered*: set the variables on the `ver` process with `std::env::set_var`.
     It lost because `set_var` is unsafe in edition 2024 and would leak into later targets of the same process.
2. **Credentials stay stripped first, and the load refuses them in `env`.**
   `process::is_credential` reads the same list `apply_env` removes, so the two cannot drift.
   - *Alternative considered*: let `env` override a stripped credential.
     It lost because a config file would then decide which child receives a release token.
3. **The step limit is a validated `StepTimeout` with a 120-minute ceiling.**
   The job limit is three step limits: `prepare`, `build`, and the setup, signing and upload around them, which is the 45 minutes the job already had at the 15-minute default.
   120 keeps the job within the 360 minutes GitHub allows a hosted job.
   - *Alternative considered*: keep the 45-minute job limit fixed.
     It lost because a step limit above about 20 minutes would then be cut off by the job limit.
   - *Alternative considered*: a separate `job_timeout_minutes` key.
     It lost because a second key adds a way to declare a job shorter than its own steps.
4. **Override and disable paths.**
   Omitting `timeout_minutes` keeps 15 minutes per step and 45 per job, and omitting `env` adds no variable.
   Vendored builds keep the fixed 15-minute limit, since they declare no per-target settings.
