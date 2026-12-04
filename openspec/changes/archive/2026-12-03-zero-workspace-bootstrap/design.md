# Design: Bootstrap 0.0.0 Cargo workspaces and initial `.ctl/ver.yaml` adoption

## Decisions

### 1. Plan Cargo workspaces at `0.0.0` in `pending::zero_planned`

`zero_planned` drops its `workspace_members(...).is_some()` guard and inspects every upload of a `0.0.0` package.
It returns `true` only when `uploads` is non-empty, every upload targets `Check::CratesIo`, no member returns `IndexStatus::Unlisted`, and either any member is already `IndexStatus::Listed` at `0.0.0` or `new_crates.allows(name)` covers a `IndexStatus::NoCrate` member.

Alternative considered: require new Cargo workspaces to skip `0.0.0` bootstrap and create crates during `0.0.1` via CI `publish-new: true` or staged drafts.
That alternative lost because it forces repositories to hold a long-lived `CARGO_REGISTRY_TOKEN` secret in GitHub Actions or accept a failed first release cycle instead of reserving names and setting `trustpub_only = true` cleanly at `0.0.0` before `0.0.1`.

Public override and disable path: plain `verctl status` and `verctl release` (with `NewCrates::Off`) still omit unbootstrapped `0.0.0` workspaces; passing `--new` (`VERCTL_NEW`) or running `verctl release bootstrap [CRATE]...` opts in.

### 2. Skip declared binary assets for `0.0.0` placeholder releases

`pending::head::resolve` and `publish::assets::declared_assets` return no declared targets or packslip bundle when `bump::unreleased(&plan.version)` is true.
`verctl assets` (`assets::plan`) keeps showing the configured matrix at `0.0.0` so operators can inspect targets before `0.0.1`.

Alternative considered: require `--skip-assets` on `verctl release bootstrap` at `0.0.0`.
That alternative lost because after `v0.0.0` is published without tarballs, `check registry` and `status` still check declared targets on `v0.0.0`, blocking pull requests on repositories with mutable releases and emitting spurious shortfall warnings on repositories with immutable releases.

Public override and disable path: real releases (`0.0.1` and above) always check declared assets unless the operator passes `--skip-assets` (`VERCTL_SKIP_ASSETS`) or removes `assets` from `.ctl/ver.yaml`.

### 3. Check config adoption and Cargo publish settings at the default branch tip

`registry_check::crates_at` reads `config_path` at the default branch tip via a minimal `TipConfig` serde struct (`packages` with `path` and optional `publisher`), ignoring unknown fields the way `pending::targets::DeclaredTargets` does.
When `config_path` exists in the working tree and is absent at `tip`, or `tip` lacks the package path or sets `publisher: none`, the package's crates are classified as `Origin::PullRequest`.
`on_default_branch` reuses `pending::cargo::publishable_package_name` so crates marked `publish = false` or `publish = []` at `tip` also classify as `Origin::PullRequest`.
Existing public library signatures (`registry_check::crates`, `registry_check::registry`, `registry_check::prove`, `trust_check::check`) keep their signatures and delegate with `root.join(config::FILE)` so `verctl-release` remains semver-compatible.

Alternative considered: parse the default branch's `.ctl/ver.yaml` with the full `Config` schema.
That alternative lost because schema changes across `verctl` releases would break reading older configs at the default branch tip.

Public override and disable path: once the pull request lands on the default branch, `tip` contains `.ctl/ver.yaml` and the publishable manifest, so `Origin::DefaultBranch` applies immediately on every later pull request with no flag to disable existence proofs.
