# Tasks

The pull request's CI verifies every compile, format, lint, and test task.
The evidence below comes from one run of `mise run verify` and the workflow lints on a Linux build host, before the first push, so no task counts as proved by CI yet.

## 1. Configuration

- [x] 1.1 `packslip` parses as a tracked path, and its bundle joins the declared assets of the Release that carries the tarballs.
  Verify: the `config` and `pending` packslip tests pass in CI, including the untracked and omitted cases.
  - 2026-11-29 (UTC), box run: [`tests/drafts.rs`](../../../../crates/cli/tests/it/drafts.rs) `an_untracked_packslip_manifest_fails_the_load`, and `a_packslip_without_a_target_fails_the_load` and `a_packslip_adds_its_manifest_to_the_github_output` in [`src/assets.rs`](../../../../crates/release/src/assets.rs), pass.
    The `pending` tests in [`src/pending.rs`](../../../../crates/release/src/pending.rs) cover a draft without its bundle, a published Release with and without it, an immutable one, and a packslip added after a release.
- [x] 1.2 An asset target's `tarball` template renders, the default name is unchanged, and two targets with one name fail the load.
  Verify: the `assets` name tests pass in CI, and the existing asset snapshots are unchanged.
  - 2026-11-29 (UTC), box run: `a_tarball_template_gives_each_target_its_own_name`, `two_targets_with_one_tarball_name_fail_the_load_naming_both` and `a_tarball_template_is_a_plain_tar_gz_name_with_known_placeholders` pass, and no existing snapshot changed.
    The clash test sets a built-in `linux-x64: {}` beside an explicit musl target that renders the same default name.
- [x] 1.3 An asset target may set its own `prepare` and `build`, which replace the shared ones for that target alone.
  Verify: the `assets` recipe tests pass in CI, including a target that wins, a target that falls back, and an unknown key.
  - 2026-11-29 (UTC), box run: `a_target_prepare_and_build_beat_the_shared_ones`, `a_target_without_a_recipe_takes_the_shared_one_or_the_stock_one`, `a_target_build_drops_the_stock_prepare` and `an_unknown_target_key_is_still_refused` pass.

## 2. Release verbs

- [x] 2.1 `status --github-output` outputs `uploaded`, the declared tarballs already uploaded to the draft, empty with no draft.
  Verify: the `pending` uploaded tests pass in CI against a mocked API.
  - 2026-11-29 (UTC), box run: `a_draft_without_its_bundle_is_planned_with_its_tarballs_uploaded` in [`tests/drafts.rs`](../../../../crates/cli/tests/it/drafts.rs) reads `uploaded` from a mocked draft, and `with_no_release_nothing_is_uploaded` in `src/pending.rs` covers no Release.
- [x] 2.2 `verctl release` uploads `packslip.sigstore.json` and keeps the draft until it is uploaded.
  Verify: the `publish` bundle tests pass in CI.
  - 2026-11-29 (UTC), box run: `the_bundle_is_uploaded_with_the_tarball_and_the_draft_published` and `a_missing_bundle_leaves_the_draft_and_warns` in `tests/drafts.rs` pass.
    The second asserts the warning `draft <url> lacks packslip.sigstore.json`, no publish of the draft, and no read of the tag after the run.
- [x] 2.3 `release asset` packs the prebuilt binary only for a target of the triple it was built for.
  Verify: the `assets` prebuilt tests pass in CI, with a musl target that ignores a glibc prebuilt and compiles.
  - 2026-11-29 (UTC), box run: `a_musl_target_ignores_a_glibc_prebuilt_and_compiles` and `a_prebuilt_without_its_triple_packs_for_every_target` pass.
  - 2026-11-29 (UTC), the change `release-workflow-flags` replaced `--prebuilt-triple` with `--prebuilt-self`, which takes the triple from `build.rs`.
    `a_musl_target_ignores_a_glibc_prebuilt_and_compiles` still covers the musl case.

## 3. Workflow

- [x] 3.1 `plan` outputs the manifest path, `uploaded`, the asset tag and its version commit; `publish` runs the action pinned at v1.11.5 by commit with `download` set to `uploaded`, then `release`, and requests `attestations: write`.
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI.
  - 2026-11-29 (UTC), box run: both lints pass, the policy with 95 tests and no failure.
    That host has no shellcheck, so the `run:` blocks of the new steps were not shell-checked.
    The signing step itself runs only in a release.
- [ ] 3.2 `self-release.yml` grants `attestations: write`, and `.ctl/packslip.toml` declares `verctl`, its bash, zsh, fish, PowerShell and elvish completions, and its skill.
  Verify: the release run after merge publishes `packslip.sigstore.json`, and `packslip verify` accepts it for `github.com/victor-software-house/verctl`.
- [ ] 3.3 The musl targets build verctl for `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`, statically linked.
  Verify: the release run uploads `verctl_<version>_linux_x64_musl.tar.gz` and `verctl_<version>_linux_arm64_musl.tar.gz`, and `file` on the binary in each says statically linked.
  - 2026-11-29 (UTC), box run: on a NixOS box, with a nixpkgs `musl-gcc` on `PATH`, `mise run musl:prepare` and `mise run musl:build` built `x86_64-unknown-linux-musl` and `file` reported `static-pie linked`.
    The `apt-get install musl-tools` branch and the arm64 build ran nowhere: that host is neither Ubuntu nor arm64.
- [ ] 3.4 The `packslip-key` secret switches the `publish` job to an attest step over this run's tarballs and one `mise run ver release sign` step, with no `run:` script; the keyless step is unchanged apart from its `if`.
  Verify: `mise run lint:workflows` and `mise run lint:workflow-policy` pass in CI, and `rg -n 'packslip-files|install-packslip|Delete the packslip key' .github/workflows/release.yml` finds nothing.
- [ ] 3.5 `verctl release sign` signs with the key from `VERCTL_PACKSLIP_KEY` and no log entry, and leaves no key file.
  Verify: the `sign` unit tests (argv, key file mode and removal, missing packslip, a stub packslip) and the `release_sign_*` tests in `tests/assets.rs` pass in CI.
  A release of a private repository that passes `packslip-key` then publishes `packslip.sigstore.json`, which `packslip verify --pubkey release.pub --allow-unlogged` accepts, and `mise install packslip:github.com/<owner>/<repo>` with `pubkey` and `allow_unlogged = true` installs.
  No such release has run yet, so that end-to-end check is unproved.
- [ ] 3.6 The served `ver` task installs packslip 1.11.5, and a locked caller's `mise lock` records it.
  Verify: `verctl check served` passes in CI, and a caller's `mise lock` lists packslip.
  - 2026-11-29 (UTC), local probe with mise 2026.11.14: `mise lock` over a file task with `#MISE tools = { packslip = "1.11.5" }` and `locked = true` wrote a `packslip:packslip.dev` entry with jdx's signer for linux-x64, linux-arm64 and macos-arm64.
    No caller has locked it yet.

## 4. Consumers

- [ ] 4.1 mise installs and locks the release on every platform it ships.
  Verify: a workflow on `ubuntu-26.04`, `ubuntu-26.04-arm` and `xcode-27` runs `mise use packslip:github.com/victor-software-house/verctl@<version>`, then `mise lock --platform linux-x64,linux-arm64,macos-arm64`, and the lock lists all three.
- [ ] 4.2 The first TAB completes through mise in bash, zsh, fish and PowerShell.
  Verify: the same workflow activates mise in each shell, types `verctl`, a space and a TAB through a pseudo-terminal, and sees the verb list.
- [ ] 4.3 `mise skills ls` lists the `verctl` skill for the installed version.
  Verify: the same workflow prints it.

## 5. Docs

- [x] 5.1 The operator instructions, the skill, the README and `examples/ver.yaml` describe `packslip` and `tarball`.
  Verify: `cargo test operator_docs` passes in CI.
  - 2026-11-29 (UTC), box run: `operator_docs` passes against the re-rendered [skill](../../../../crates/cli/templates/SKILL.md.jinja) and [instructions](../../../../crates/cli/templates/instructions.md.jinja).
- [ ] 5.2 The workflow header, the README, the operator instructions, the skill and `examples/workflows/release.yml` describe `packslip-key`, `release sign`, the `mise lock` a caller runs, `pubkey` and `allow_unlogged`.
  Verify: `cargo test operator_docs` passes in CI.
  The templates and the committed renders were edited by hand with the same text, so CI is the first check of the match.
