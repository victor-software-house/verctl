# Design: native macOS Developer ID signing and notarization in release assets

This design covers [VER-173][tasks] and builds on [`release-asset-formats`][release-asset-formats] and [`.github/workflows/release.yml`][release-yml].

## 1. Declarative schema in `.ctl/ver.yaml`

Add three fields to `AssetTarget` in [`crates/verctl-core/src/config/assets.rs`][config-assets]:

1. **`macos_signing: MacosSigning`** (`#[serde(default)]` = `MacosSigning::None`):
   - `none`: default when omitted; leaves signing disabled and preserves existing behavior for all existing configs.
   - `app`: requires `Developer ID Application` and notary credentials; covers signed `arm64` Mach-O executables in `tar.gz` or `zip` archives (and `.app.zip` bundles).
   - `installer`: requires `Developer ID Application`, `Developer ID Installer`, and notary credentials; covers signed, notarized, stapled `.pkg` installers (and companion `.app.zip` or `.mobileconfig` raw targets).
   - Validation at `Config::load`: fails naming `assets.<id>.macos_signing` whenever the target's resolved OS is not `darwin` or `macos`.
2. **`info_plist: Option<PathBuf>`** (validated with `inside_the_repo`):
   - Optional path to an `Info.plist` embedded into the Mach-O `__TEXT,__info_plist` section (via linker arg `-Wl,-sectcreate,__TEXT,__info_plist,<abs_path>` on stock Cargo builds, or exposed as `{info_plist}` placeholder in custom `build` argv).
   - Validation at `Config::load`: fails when `macos_signing` is `none`, or when `format` is `raw` (where the bundle owns its `Contents/Info.plist`).
3. **`sign: Option<Vec<String>>`** (non-empty argv when set, placeholders `{binary}`, `{file}`, `{version}`, `{id}`, `{os}`, `{arch}`, `{triple}`):
   - For archive targets (`tar.gz`, `zip`), overrides only signing (for example custom `--entitlements`); `verctl` still runs `notarytool` and verification.
     For `raw` targets, `verctl` does not run `notarytool`, so `sign` (or `build`) signs, notarizes, and staples before `verctl` runs extension verification (stapling does not apply to `.mobileconfig`).
   - Validation at `Config::load`: fails when `macos_signing` is `none`.

### Alternatives considered

- **Boolean `sign: true` flag:** cannot distinguish `Developer ID Application` alone (signed CLIs) from `Developer ID Installer` (`.pkg` installers), forcing unnecessary installer certificate access on CLI releases.
- **Requiring every CLI repository to write a custom `build` wrapper script for `codesign` and `notarytool`:** duplicates signing flags and notary polling across every Rust CLI repository.

## 2. Built-in signing, notarization, and verification in `verctl release asset`

1. **Archive targets (`format: tar.gz` or `zip`) with `macos_signing: app`:**
   - After `build` and before archive packing:
     - `verctl release asset` checks `NOTARY_KEY_PATH`, `NOTARY_KEY_ID`, and `NOTARY_ISSUER_ID`, failing before signing if any is missing with no ad-hoc `-` fallback.
     - When `sign` is omitted, it signs each executable with `codesign --force --options runtime --timestamp --sign "Developer ID Application" <path>`; when `sign` is set, it runs that argv instead (for example to pass custom `--entitlements`).
     - In both paths, `verctl` always creates a temp zip via `ditto -c -k --keepParent`, runs `xcrun notarytool submit <zip> --key "$NOTARY_KEY_PATH" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" --wait --output-format json`, fails unless `status` is `"Accepted"` (printing `xcrun notarytool log <id>` on failure), and removes the temp zip.
     - In both paths, `verctl` always runs `codesign --verify --strict --verbose=2 <path>` and checks that `codesign -dv` reports `runtime` and no ad-hoc signature before packing.
   - **Disable:** omit `macos_signing` or set `macos_signing: none`.
2. **Raw targets (`format: raw`) with `macos_signing: installer` or `app`:**
   - `build` produces the `.pkg` installer, `.app.zip`, or `.mobileconfig`.
   - When `sign` is set, `verctl release asset` runs `sign` after `build`.
   - Verification always runs after any `sign` step and before staging, dispatched by raw file extension regardless of `app` vs `installer` mode:
     - Any raw file ending in `.pkg` runs `pkgutil --check-signature <file>`, `spctl --assess -vv --type install <file>`, and `xcrun stapler validate <file>`.
     - Any raw file ending in `.app.zip` unpacks via `ditto -x -k` into a temp dir and runs `codesign --verify --strict --deep`, `spctl --assess -vv --type execute`, and `xcrun stapler validate` on the `.app` bundle.
     - Any raw `.mobileconfig` runs `security cms -D -i <file>` and checks the signer chain against the system trust store (such as `openssl smime -verify -inform DER`).
       The signer Team ID must match our Developer ID identity, rejecting self-signed or untrusted signers.
     - `Config::load` rejects any other `raw` file extension under non-`none` `macos_signing` so no signed raw asset can skip verification.

### Alternatives considered

- **Falling back to `codesign --sign -` when keys are missing:** this breaks the strict Developer ID rule.
  It ships unsigned binaries that fail Gatekeeper, Data Protection Keychain, and `SecCode` checks.
- **Submitting the final `.tar.gz` to Apple:** Apple's notary service accepts `.zip`, `.pkg`, and `.dmg`, not `.tar.gz`.
  Submitting a temp zip before tar packing binds the Mach-O hash while keeping `packslip` `.tar.gz` consumers working.

## 3. Reusable workflow integration in `.github/workflows/release.yml`

1. **Plan matrix output (`verctl status --github-output`):**
   - Each `matrix.include` object adds `"macos_signing": "none" | "app" | "installer"`.
2. **New optional inputs and secrets on `workflow_call`:**
   - Inputs:
     - `assets-environment` (string, default `""`): GitHub environment applied to signed macOS asset legs (such as `release`), empty when unused.
     - `macos-signing-workload-id` (string, default `""`): 1Password workload ID (`OP_WORKLOAD_ID`).
     - `macos-signing-environment-id` (string, default `""`): 1Password Environment ID (`OP_ENVIRONMENT_ID`).
   - Secrets:
     - `macos-signing-integration-key` (`required: false`): 1Password integration key (`OP_INTEGRATION_KEY`).
     - `macos-provisioning-profile` (`required: false`): base64-encoded Developer ID provisioning profile passed as `MACOS_PROVISIONING_PROFILE` to the build step so public repositories never hardcode a Team ID.
3. **`assets` job steps:**
   - Runs in `environment: ${{ matrix.macos_signing != 'none' && inputs.assets-environment || '' }}` so Linux and unsigned legs never block on a protected signing environment.
   - Before `Build the tarball`, when `matrix.macos_signing != 'none'`, invokes `victor-software-house/actions/macos-signing@<pinned-sha>` with `installer: ${{ matrix.macos_signing == 'installer' }}`.
   - Passes `MACOS_PROVISIONING_PROFILE: ${{ matrix.macos_signing != 'none' && secrets.macos-provisioning-profile || '' }}` only to the build step.
   - After artifact upload, runs `victor-software-house/actions/macos-signing/delete@<pinned-sha>` with `if: always() && matrix.macos_signing != 'none'`.
   - **Override / disable:** callers that build and sign macOS assets in an external job keep `external: true` and leave the signing inputs unset.

### Alternatives considered

- **Running a separate `macos-assets` job beside `assets`:** splits artifact upload, `packslip` attestation, and rerun behavior across two jobs when one matrix field handles both cleanly.
- **Passing raw `.p12` base64 secrets directly to `release.yml`:** bypasses 1Password Credential Broker OIDC and multiplies long-lived certificate secrets across repositories.

[tasks]: ../../../tasks.yaml
[release-asset-formats]: ../../../openspec/specs/release-asset-formats/spec.md
[config-assets]: ../../../crates/verctl-core/src/config/assets.rs
[release-yml]: ../../../.github/workflows/release.yml
