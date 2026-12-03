# Design

## 1. Schema and defaults (`verctl-core`)

Each target under `assets.<id>` in `.ctl/ver.yaml` keeps all existing defaults and gains four orthogonal fields parsed once at [`Config::load`][config] and validated with `garde`.

### 1.1 `AssetFormat` enum

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum AssetFormat {
    #[default]
    #[serde(rename = "tar.gz")]
    TarGz,
    #[serde(rename = "zip")]
    Zip,
    #[serde(rename = "raw")]
    Raw,
}
```

- **Default:** `tar.gz` when omitted.
  Existing configs render identical names and run the same `tar czf` command.
- **Alternative considered:** inferring the packaging format from the filename suffix (`.tar.gz`, `.zip`, anything else = raw).
- **Why it lost:** an implicit suffix rule hides typos.
  For instance, `.tgz` or `.tar.zst` would switch to `raw` mode and look for an unpacked file.
  An explicit enum matches `verctl`'s schema rule in [`AGENTS.md`][agents].

### 1.2 `name` and backwards-compatible `tarball`

- `assets.<id>.name` accepts any plain filename (validated by `validate::one_file_name`, no path separators or `..`) with placeholders `{bin}`, `{version}`, `{os}`, `{arch}`, and `{id}`.
- Default asset filename when both `name` and `tarball` are omitted:
  - `format: tar.gz`: `{bin}_{version}_{os}_{arch}.tar.gz` (unchanged).
  - `format: zip`: `{bin}_{version}_{os}_{arch}.zip`.
  - `format: raw`: basename of `file` after placeholder expansion (for example, `build/App.pkg` defaults to `App.pkg`).
    When `external: true` and `file` is omitted, `name` is required.
- Validation rules enforced at [`Config::load`][config]:
  - Setting both `tarball` and `name` fails.
  - Setting `tarball` when `format != tar.gz` fails and names `name` as the replacement.
  - Setting `name` with `{bin}_{version}_{os}_{arch}.tar.gz` on `format: tar.gz` works identically to `tarball`.
  - [`asset_name_clash`][asset-rules] (generalizing `tarball_clash`) fails when two targets render the same asset filename.
- **Alternative considered:** renaming `tarball` to `name` immediately and rejecting `tarball`.
  **Why it lost:** removing `tarball` is a breaking change for every existing `.ctl/ver.yaml` on `0.9.x`.
  Keeping `tarball` valid for `tar.gz` makes this an additive patch release, while `name` serves all formats uniformly.

### 1.3 `file` for `format: raw`

- `assets.<id>.file` names one repository-relative path (validated by `inside_the_repo`) with placeholders `{bin}`, `{version}`, `{id}`, `{os}`, `{arch}`, and `{triple}`.
- Validation rules:
  - `file` is refused unless `format == raw`.
  - `format == raw` with `external == false` requires `file`.
  - `format == raw` refuses `assets.<id>.files` (packing a list of files applies only to archives).
  - When a repository mixes archive and `raw` targets, `assets.generated` applies only to archive targets (`tar.gz`, `zip`).
    A config where every target is `raw` and `assets.generated` is non-empty fails at `Config::load` naming `assets.generated`.
- **Alternative considered:** reusing `assets.binary` for raw files.
  **Why it lost:** `assets.binary` means an executable that `tar` packs as `{bin}` inside an archive and supports `--prebuilt-self`.
  A `.pkg`, `.dmg`, or `.msi` is already packaged for distribution.

### 1.4 `external: bool` (default `false`)

- Some deliverables require a dedicated signing environment (such as Apple Developer ID certificates, notarization keys, or a hardware security module in a protected GitHub `environment`) that the generic `release.yml` asset matrix lacks.
- When `external: true`:
  - `runner`, `prepare`, `build`, `triple`, `os`, and `arch` are optional (except `os`/`arch` when referenced by `name` or `file` placeholders).
  - `verctl status --github-output` omits the target from `matrix` (no `verctl release asset` job is scheduled for it) while keeping its resolved asset name in `declared`.
  - `verctl release asset <id>` fails with an actionable message stating that `<id>` is external and must be passed to `verctl release --assets-dir`.
  - `verctl release --assets-dir <dir>` uploads the file from `<dir>/<name>` into the draft Release before publishing, and leaves the draft unpublished if any declared asset (built or external) is missing.
  - Override and disable paths: `VERCTL_SKIP_ASSETS=true` (`--skip-assets`) skips asset completeness for both built and external targets; `VERCTL_DECLARED_ASSETS` overrides the expected list explicitly.
- **Alternative considered:** relying only on `VERCTL_DECLARED_ASSETS` with undeclared files in `--assets-dir`.
  **Why it lost:** undeclared assets cannot be validated by `verctl check`, planned by `verctl status`, checked by `verctl check registry` (release gate), or attested by `packslip`.
  Declaring them in `.ctl/ver.yaml` gives every verb the same list.

## 2. Staging and packing (`verctl-release/src/assets.rs`)

`Pack` gains a `Raw(String)` variant alongside `Binary(String)` and `Files { dir, files, list }`:

1. **`format: tar.gz`:** runs `prepare`, `build`, `generate`, and `tar czf <root>/<name> -C <dir> -- <files...>` (unchanged).
2. **`format: zip`:** runs `prepare`, `build`, `generate`, and writes `<root>/<name>` as a zip archive using a pure-Rust zip writer (no external `zip` binary dependency on minimal Linux containers) preserving Unix executable bits (`0755`/`0644`).
   - **Alternative considered:** shelling out to system `zip`.
   - **Why it lost:** minimal Linux runners and containers often omit Info-ZIP `zip`, and a small Rust writer keeps deterministic timestamps and permissions across Linux and macOS.
3. **`format: raw` (when `external: false`):** runs `prepare` and `build`.
   It checks via `symlink_metadata` that the expanded `file` is a regular file and never a symlink.
   It canonicalizes `file` and verifies it stays under the canonical repository root.
   Then it checks `<root>/<name>` with `symlink_metadata` to confirm it is absent or a regular file under the canonical repository root.
   When source and destination share a device and inode, staging keeps the file in place before any write.
   Otherwise it copies `file` to a temporary file in `<root>` and renames it onto `<root>/<name>`, without invoking `tar`.
4. **`--prebuilt`:** continues to apply to `Binary` targets only; for `raw` targets the file is already built externally (`external: true`) or produced by `build`.

## 3. Content-Type inference (`verctl-github`)

[`upload_release_asset_with`][github] sets `Content-Type` from the uploaded asset filename extension instead of relying on a single hardcoded value:

| Suffix | `Content-Type` |
|:--|:--|
| `.tar.gz`, `.tgz` | `application/gzip` |
| `.zip` | `application/zip` |
| `.pkg` | `application/octet-stream` |
| `.dmg` | `application/x-apple-diskimage` |
| `.deb` | `application/vnd.debian.binary-package` |
| `.rpm` | `application/x-rpm` |
| `.msi` | `application/x-msi` |
| `.json` | `application/json` |
| `.sha256`, `.txt` | `text/plain; charset=utf-8` |
| Any other suffix | `application/octet-stream` |

GitHub's upload API accepts all of these and stores them on each asset record.

## 4. Packslip and workflow outputs (`verctl-release`, `.github/workflows/release.yml`)

- [`packslip.rs`][packslip] already iterates over declared asset names without requiring `.tar.gz`; update doc comments and tests to cover `.pkg` and `.zip` assets beside `.tar.gz`.
- [`.github/workflows/release.yml`][release-yml] adds `workflow_call` outputs `released`, `tag`, and `version` sourced from the `plan` and `publish` jobs so a caller workflow can run a post-release job (such as a package-manager tap bump) with `needs: release` and `if: needs.release.outputs.released == 'true'`.
- For hand-written workflows with protected signing jobs, a repository runs:
  1. `plan` job: `verctl status --github-output "$GITHUB_OUTPUT"` (writes `pending`, `tag`, `version`, `declared`, `matrix`).
  2. Signing / packaging jobs (in `environment: release`): produce `App.pkg` and platform archives, attest provenance, upload workflow artifacts.
  3. `publish` job: downloads artifacts into one directory and calls [`actions/publish`][publish-action] with `assets-dir: build` (`verctl release --assets-dir build`).
  No `gh release create --draft` command and no API polling loop are needed because `verctl release` creates the draft, uploads every declared asset to its exact `release.id`, and publishes atomically.

## 5. Compatibility and rollout

- Every existing `.ctl/ver.yaml` keeps working unchanged because `format` defaults to `tar.gz`, `external` defaults to `false`, and `tarball` remains accepted for `tar.gz`.
- Ships as a single patch release (no breaking change).
- All `ctl-bundle-contract` surfaces move in the same implementation slice: `verctl-core`, `verctl-github`, `verctl-release`, `verctl`, `.github/workflows/release.yml`, `actions/`, `src/instructions.md`, `skills/verctl/SKILL.md`, `README.md`, `AGENTS.md`, rustdoc, and a `.changeset/` fragment.

[agents]: ../../../../AGENTS.md
[asset-rules]: ../../../../crates/verctl-core/src/rules/asset_rules.rs
[config]: ../../../../crates/verctl-core/src/config.rs
[github]: ../../../../crates/verctl-github/src/lib.rs
[packslip]: ../../../../crates/verctl-release/src/packslip.rs
[publish-action]: ../../../../actions/publish/action.yml
[release-yml]: ../../../../.github/workflows/release.yml
