# Design: declarative macOS Tier 2/3 packaging and direct packslip `ver` binary

This design covers [VER-181][tasks].
It builds on [VER-173][ver-173], [VER-174][ver-174], [`building-blocks`][building-blocks], and [`.github/workflows/release.yml`][release-yml].

## 1. Architecture boundary: `actions` vs `mise` vs `ver`

1. **`actions` owns runner and credential provisioning only:** [`victor-software-house/actions/macos-signing`][actions-macos-signing] (idiomatic zsh) loads 1Password OIDC secrets into a temporary keychain.
   It imports Developer ID identities and the notary key, installs the provisioning profile into Xcode 16+ and MobileDevice folders, exports `NOTARY_*` and `MACOS_*` variables, and deletes everything under `if: always()`.
   `ver` never manages keychains, 1Password, or OS package installs.
2. **`mise` owns external CLI toolchains on `PATH`:** `ver` assumes a configured `mise` environment and runs tools directly from `PATH` with no downloads or runtime version probes.
   For macOS packaging, 16 of 17 invoked binaries (`codesign`, `pkgbuild`, `productbuild`, `pkgutil`, `spctl`, `plutil`, `security`, `ditto`, `lipo`, `lsbom`, `xmllint`, `openssl`, `uuidgen`, `/usr/libexec/PlistBuddy`, `xcrun`, `xcodebuild`) ship in macOS and Xcode.
   Only optional `xcodegen` is external.
3. **`ver` owns all assembly, signing, notarization, verification, attestation, and publishing:** one provider handles Tier 1, Tier 2, Tier 3, `.mobileconfig`, and verification.
   Keeping `codesign`, `notarytool`, `stapler`, `pkgbuild`, `productbuild`, `spctl`, `lsbom`, and `security cms` in one binary lets `ver release asset <id>` run identically locally and in CI.

### Alternatives considered

- **Splitting Tier 2/3 packaging into `actions/macos-package`:** splits signing and notarization across two repositories and traps `.pkg` builds inside a GitHub Actions wrapper.
- **Stamping copied shell scripts into every consumer repository:** drifts across repositories, duplicates `ver` and `actions/macos-signing`, and forces public consumers to copy external scaffolding.

## 2. Declarative schema (`assets.<id>.macos`)

Add an optional `macos: Option<MacosPackage>` field on `AssetTarget` in [`crates/core/src/config/assets.rs`][config-assets], with types in `crates/core/src/config/macos.rs` and validation in `crates/core/src/rules/macos_rules.rs`.
It is valid when the resolved OS is `darwin` or `macos`, `external` is `false`, `format` is `raw`, and `macos_signing` is `app` or `installer`.
Every value has a sensible default and an opt-in override.

1. **App source (closed enum `MacosAppSource`, mutually exclusive):**
   - **Tier 2 (`bundle:`):** sets `app_name`, `bundle_id`, `binary` (path template), and `info_plist`.
     Optional fields cover `entitlements`, `icon_catalog`, `icon_name` (default `"AppIcon"`), `deployment_target` (default `"27.0"`), `embed_profile` (default `true` when `MACOS_PROFILE_PATH` exists), `launch_agents`, and `app_identity` (default `"Developer ID Application"`).
     `ver` assembles `<build_dir>/<app_name>.app` under `umask 022` (keeping `CodeResources` readable for `SMAppService`), compiles icons via `xcrun actool` when configured, and signs with hardened runtime and timestamp.
   - **Tier 3 (`xcode:`):** sets `project`, `scheme`, and `bundle_id`, with optional `app_name` (defaults to `scheme`), `app_identity` (default `"Developer ID Application"`), and `archive_args`.
     Optional `generate_cmd` defaults to `["xcodegen", "generate"]` when `project.yml` exists, and an empty list disables generation.
     When `export_options` is omitted, `ver` generates `ExportOptions.plist` from `MACOS_TEAM_ID`, `MACOS_PROFILE_UUID`, optional `extra_profiles`, and optional `icloud_environment` (`Production` or `Development`).
     Optional `team_setting` and `profile_uuid_setting` default to `"DEVELOPMENT_TEAM"` and `"PROVISIONING_PROFILE_SPECIFIER"`.
     `ver` runs generation (when enabled), `xcodebuild archive`, and `xcodebuild -exportArchive` into `<build_dir>/export/<app_name>.app`.
2. **Installer package and single-ticket notarization (`pkg:`, optional; requires `macos_signing: installer`):**
   - Declares `identifier` (reverse-DNS pkg ID) plus optional `pkg_name` (default `<app_name>.pkg`), `installer_identity` (default `"Developer ID Installer"`), `scripts_dir`, `resources_dir`, `extra_payload` (`src`, `dest`, `mode` default `"0644"`), and `app_zip` (default `true`).
   - Omitting `component_plist` runs `pkgbuild --analyze` and sets `BundleIsRelocatable = false`.
   - Omitting `distribution_xml` generates an `arm64`, `min_os`, `enable_localSystem="true"` `Distribution` XML.
   - `ver` runs `pkgbuild --ownership recommended` and `productbuild --sign <installer_identity> --timestamp`, submits the `.pkg` **once** via `xcrun notarytool submit --wait --output-format json`, staples **both** `.pkg` and `.app`, and zips `<app_name>.app.zip` via `ditto -c -k --keepParent`.
   - When `pkg:` is omitted (`macos_signing: app`), `ver` notarizes `<app_name>.app.zip`, staples `<app_name>.app`, and re-zips `<app_name>.app.zip`.
3. **Configuration profile (`mobileconfig:`, optional):**
   - Closed enum `MobileconfigSpec` supports `Template { template, team_key_path, name }` or `ServiceManagement { display_name, name }`.
   - `ver` reads the verified 10-character `TeamIdentifier` from the signed `.app`, lints the plist with `plutil -lint`, and signs it with Cryptographic Message Syntax (CMS) via `security cms -S -N <app_identity>`.
4. **Unified declarative verification (`verify:`, optional):**
   - Always runs baseline signature, Gatekeeper, stapler, and CMS checks from [VER-173][ver-173].
   - Optional `icon_name` asserts `CFBundleIconName` in `Info.plist` and presence in `Assets.car` via `xcrun assetutil --info`.
   - Optional `entitlements` evaluates typed assertions (`present`, `equals`, `exact_single_list`, `suffix_match`) against `codesign -d --entitlements :-` XML.
   - Optional `distribution` asserts `<title>`, `hostArchitectures="arm64"`, `allowed-os-versions/@min`, and `enable_localSystem="true"` on expanded `Distribution` XML.
   - Optional `payload_owners` asserts each path exists in `pkgutil --payload-files` with expected `uid:gid mode` (default `root:wheel 100644`) in `lsbom`.
5. **Derived outputs, override, and disable paths:**
   - Omitting `outputs` alongside `macos:` derives produced filenames (`.pkg`, `.app.zip`, `.mobileconfig`) automatically in `declared`, `AssetJob.assets`, `asset_paths`, and `packslip`.
   - **Override:** set explicit `outputs`, `export_options`, `component_plist`, `distribution_xml`, `generate_cmd`, `build`, or `sign` (such as an adapter script if a tool's output format changes) to replace any phase cleanly.
   - **Disable:** omit `macos:` on `AssetTarget` to use plain `format: raw` with custom `build` and `outputs`.

### Alternatives considered

- **Notarizing `.app.zip` and `.pkg` separately:** doubles Apple notarization wait time (~3–5 extra minutes per release) when Apple's `.pkg` ticket already covers the embedded `.app`.
- **Requiring a static `ExportOptions.plist` file in each repo:** forces public repositories to embed or template their Apple Team ID outside `ver`.

## 3. Direct `packslip:` distribution, `ver` binary, and outside-`mise` notice

Inspection of `jdx/mise` (`crates/mise-util/src/git.rs` and `src/config/remote_include.rs`) and isolated Linux tests on `mise 2026.12.2` established three facts:

1. Remote `git::` task and config includes run a full, non-shallow, non-sparse clone of the entire repository (~25 MB for `verctl`), and tag-pinned config includes re-clone on TTL expiry.
2. `.config/packslip.toml` already ships the signed executable, native completions for five shells, the usage spec, and `skills/verctl`, and `actions/mise` places mise shims directly on `GITHUB_PATH`.
3. Native `mise` `[tools]` entries with `lazy = true` and `lazy_bins` skip download on `mise install --locked` and lazily install strictly from `mise.lock` on first command call (even under `not_found_auto_install = false` and `MISE_AUTO_INSTALL=false`).
   They pass offline `mise lock --check`, reject tampered checksums, and let any repository override versions with zero duplicate lockfile entries.

Design:

1. **Binary rename to `ver` (crate stays `verctl`, env stays `VERCTL_*`):**
   - Ship only the `ver` executable (`[[bin]] name = "ver"` in [`crates/cli/Cargo.toml`][cli-cargo], `bin = ["ver"]` in [`.config/packslip.toml`][packslip-toml], `assets.bin = "ver"` and `share/usage/ver.kdl` in [`.config/ver.toml`][ver-toml]).
   - Keep crate name `verctl`, repository `victor-software-house/verctl`, `packslip:victor-software-house/verctl`, and `VERCTL_*` environment variables (matching `qctl` -> `QCTL_*` and avoiding generic `VER_*` shell collisions).
2. **Retire `tasks/ver/ver` and invoke `ver` directly:**
   - Remove served `tasks/ver/ver` and `.config/templates/ver.jinja`.
   - Consumers declare `ver` directly in `mise.toml` `[tools]` with `lazy = true, lazy_bins = ["ver"]`, plus optional `packslip` (`lazy = true, lazy_bins = ["packslip"]`) and `xcodegen` (`os = ["macos"], lazy = true, lazy_bins = ["xcodegen"]`) only where used.
   - [`.github/workflows/release.yml`][release-yml] and `actions/*` invoke `ver` directly without `mise run ver` or `mise exec --`.
3. **Outside-`mise` notice (no heavy runtime probing):** `ver` assumes tools on `PATH` come from a compatible `mise` environment.
   Tool-invoking commands (`release`, `release asset`, `release packslip`, `version`, `semver`) check for `__MISE_DIFF`, `__MISE_SESSION`, `MISE_SHELL`, `MISE_CONFIG_ROOT`, and `MISE_TASK_NAME`.
   When none is set, `ver` emits one notice on stderr (and in report `notices`, never corrupting JSON stdout).
   - **Override and disable:** set `VERCTL_NO_MISE_NOTICE=1` (or `--no-mise-notice`) to silence the notice in non-`mise` environments.
   - If `packslip` is missing from `PATH`, `ver release packslip` returns an actionable hint naming `[tools] packslip`.

### Alternatives considered

- **Serving `tasks/ver/ver` or `git::` toolset fragments:** forces a 25 MB full git clone per cold runner, duplicates `packslip` completions, and breaks `[tools]` overrides when `#MISE tools` pins companions.
- **Shipping both `ver` and `verctl` binaries:** doubles tarball size or adds symlink complexity and duplicates shell completions and usage specs.
- **Probing every external tool's `--version` on every run:** slows down runs and rejects compatible newer versions.

## 4. Testing strategy

1. Use fixture files under `crates/release/tests/fixtures/` and deterministic assertions for generated `ExportOptions.plist`, `Distribution` XML, `mobileconfig` XML, and planned argv sequences.
2. Never add Rust tests that string-scrape `.github/workflows/*.yml`; workflow checks stay in Rego (`policy/`) and `jactionlint`.
3. Add deterministic unit tests for `is_in_mise()` detection, `VERCTL_NO_MISE_NOTICE`, `verify:` entitlement/distribution/lsbom parsers, and `Config::parse` boundary rules.

[tasks]: ../../../../tasks.yaml
[ver-173]: ../2026-12-05-macos-release-signing/design.md
[ver-174]: ../2026-12-05-external-and-multi-file-raw-assets/design.md
[building-blocks]: ../../../specs/building-blocks/spec.md
[release-yml]: ../../../../.github/workflows/release.yml
[actions-macos-signing]: https://github.com/victor-software-house/actions/blob/10785d34ca83a78cd4ef7c148383f9b7282dbed8/macos-signing/action.yml
[config-assets]: ../../../../crates/core/src/config/assets.rs
[cli-cargo]: ../../../../crates/cli/Cargo.toml
[packslip-toml]: ../../../../.config/packslip.toml
[ver-toml]: ../../../../.config/ver.toml
