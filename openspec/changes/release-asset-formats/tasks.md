# Tasks

Queue row: [VER-170][ver-170].

## 1. Schema and validation (`verctl-core`)

- [ ] 1.1 Add `AssetFormat` (`tar.gz`, `zip`, `raw`, default `tar.gz`), `name`, `file`, and `external` to [`AssetTarget`][config] and generalize `tarball_name` / `tarball_clash` in [`asset_rules.rs`][asset-rules] to support all formats and external targets.
  Verify: unit tests in `verctl-core` pass on CI covering defaults, `raw` basename derivation, `name` override, `tarball` conflict errors, `external` runner omission, duplicate asset names, and `inside_the_repo` bounds on `file`.

## 2. Upload content types (`verctl-github`)

- [ ] 2.1 Map release asset filename suffixes to HTTP `Content-Type` headers in [`verctl-github/src/lib.rs`][github] and pass the resolved MIME type to GitHub's release asset upload endpoint.
  Verify: wiremock tests in `verctl-github` assert the `Content-Type` header for `.tar.gz`, `.zip`, `.pkg`, `.dmg`, `.deb`, `.json`, and unknown suffixes.

## 3. Asset planning, staging, zip packing, and publish (`verctl-release`)

- [ ] 3.1 Extend [`AssetsPlan`][assets] to track `AssetFormat`, `Pack::Raw`, and `external`; omit `external: true` targets from `matrix` while keeping them in `declared` and `status` shortfall checks.
  Verify: unit tests in `verctl-release` prove mixed built + external targets and external-only configs produce exact `declared` and `matrix` outputs in `status --github-output`.

- [ ] 3.2 Implement `format: raw` staging and `format: zip` packing in [`verctl-release/src/assets.rs`][assets], and reject `verctl release asset <id>` on `external: true` targets.
  Raw staging verifies both `file` and `<root>/<name>` with `symlink_metadata` inside the canonical repository root.
  It keeps `file` in place on matching device and inode, and otherwise copies via a temporary file and atomic `rename` without `tar`.
  Zip packing writes archives preserving Unix mode bits.
  Verify: integration tests in `verctl/tests/it/` exercise `release asset` for `raw`, symlink rejection, `zip`, and `external` refusal, plus `release --assets-dir` uploading `App.pkg` and `.tar.gz` into a draft and publishing atomically.

- [ ] 3.3 Verify [`packslip.rs`][packslip] signs mixed `.pkg`/`.zip`/`.tar.gz` declared assets cleanly and add regression tests in [`packslip/tests.rs`][packslip-tests].
  Verify: `packslip` tests pass in CI with mixed asset extensions.

## 4. Reusable workflow, actions, and bundle surfaces

- [ ] 4.1 Expose `released`, `tag`, and `version` `workflow_call` outputs on [`.github/workflows/release.yml`][release-yml] and update descriptions in [`actions/publish/action.yml`][publish-action] and [`actions/asset/action.yml`][asset-action] from "tarballs" to "assets".
  Verify: `mise run check:repo` (workflow lints, workflow policy, and `policy` conftest) passes in CI.

- [ ] 4.2 Update [`verctl/src/instructions.md`][instructions], [`skills/verctl/SKILL.md`][skill], [`README.md`][readme], rustdoc, and add a `.changeset/` patch fragment; verify `operator_docs` parity.
  Verify: `mise run verify` passes in CI with zero `operator_docs` drift, zero clippy warnings, and valid `verctl check`.

[asset-action]: ../../../actions/asset/action.yml
[asset-rules]: ../../../verctl-core/src/asset_rules.rs
[assets]: ../../../verctl-release/src/assets.rs
[config]: ../../../verctl-core/src/config.rs
[github]: ../../../verctl-github/src/lib.rs
[instructions]: ../../../verctl/src/instructions.md
[packslip]: ../../../verctl-release/src/packslip.rs
[packslip-tests]: ../../../verctl-release/src/packslip/tests.rs
[publish-action]: ../../../actions/publish/action.yml
[readme]: ../../../README.md
[release-yml]: ../../../.github/workflows/release.yml
[skill]: ../../../skills/verctl/SKILL.md
[ver-170]: ../../../tasks.yaml
