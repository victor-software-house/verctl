---
name: verctl
description: >-
  Operate verctl version PRs from Changesets-format fragments. Use when the
  user mentions verctl, mise run ver, Version Packages, prepare-release,
  .changeset fragments, or stack-agnostic changelog templates. Not
  @changesets/cli and not a forkctl verb.
license: MIT
version: 0.10.0-rc.4
---

# verctl

`ver instructions` is the installed contract (shipped executable `ver`, crate `verctl`, env prefix `VERCTL_*`).  
Actions and workflows run `ver` directly from `PATH` via `packslip:victor-software-house/verctl` (`lazy = true, lazy_bins = ["ver"]`).  
Pass `--no-mise-notice` (`VERCTL_NO_MISE_NOTICE=true`) to silence the outside-`mise` notice on tool-invoking commands.

## Invocation

```sh
mise run ver status
mise run ver check
mise run ver bump --pr
```

Never `mise run ver --`.

The `--` in `#USAGE mount` is mise's completion bootstrap.

## Commands

| Command | Aliases | Purpose |
|:--|:--|:--|
| `instructions` | — | Print the installed-version operator contract |
| `status` | — | List pending fragments, the asset plan, and HEAD's incomplete releases. `--github-output` writes the release workflow's plan |
| `check` | — | Run the named checks, or `fragments` and `served` when none is named |
| `bump` | — | Apply fragment bumps. `--pr` opens the Version PR. `--dry-run` previews |
| `release` | — | Release the versions on HEAD: publish with cargo or bun, and create the GitHub Release. `release asset <target>` builds one asset, `release packslip` signs the packslip, `release --new` may create the crates crates.io lacks, `release trust` registers the trusted publisher, and `release bootstrap` is `release --new` then `release trust` |
| `render` | — | Rewrite pins and render served templates at the versions on HEAD |
| `ci` | — | Plan the validation jobs declared in `[ci]` |
| `semver` | — | Check the API of each crates.io crate whose next release is a patch |
| `completion` | — | Print the script that loads shell completion for this command |

Every long option also reads `VERCTL_<LONG>` (`VERCTL_CONFIG`, `VERCTL_DRY_RUN`, `VERCTL_FORMAT`).  
A flag wins over its variable, an empty variable is unset, and `--help` names each one.  
Hand-typed flags carry short forms (`-c`, `-d`, `-n`, `-f`, `-q`, `-a`, `-p`/`-P`, `-v`, `-s`, `-N`, `-r`, `-W`, `-B`, `-T`); CI-only options stay long-only.  
A workflow or action sets them in `env:` and runs the bare verb; never rebuild argv in a shell.  
`--min-version <VERSION>` on any command fails before it runs when this verctl is older, in semver order, where a candidate orders below its stable release.

## Output

Every command returns one typed report.  
Use `--format json` for the same data without ANSI, whatever `CLICOLOR_FORCE` or `FORCE_COLOR` set.  
Piped output is `tsv` unless a flag or variable names a format: `--format pretty` or `VERCTL_FORMAT=pretty` gives the table a terminal shows.  
A failed run writes its error to stderr and nothing to stdout, as one JSON object under `--format json`.  
`--quiet` suppresses only successful human output.

## Input document

Every command takes `--input FILE`, or `--input -` for stdin, and `--input-format NAME`.  
`VERCTL_INPUT` and `VERCTL_INPUT_FORMAT` set them.  
The document is YAML or JSON: a file's extension names its format, and stdin needs `--input-format`.  
Its keys are the long option names and positional ids of the selected command, such as `dir` and `config` for `status`.

The command line beats the environment, the environment beats the document, and the document beats the default.  
A key that loses is dropped.  
An unknown key fails the run with exit code 2, naming the file, the line, and the key.

```yaml
# doc.yaml
dir: other/.changeset
```

`verctl status --input doc.yaml` then runs as `verctl status --dir other/.changeset`.

## Workflow

1. A pull request that changes behaviour adds a fragment.
2. Each push to the default branch runs the release workflow.  
   It releases every incomplete version HEAD has, from HEAD, then opens or updates the Version PR.  
   `bump` also rewrites any explicit workspace dependency requirement in a declared `Cargo.toml` or `package.json` that a bump leaves out of range.  
   It patch-bumps that dependent and records `- Updated dependencies:` in its changelog.
3. A person merges the Version PR, and verctl never merges it.
4. The push that merges it releases the new versions.

## Configuration

A repo declares everything in `.config/ver.toml`, or another supported format with the same stem (`.config/ver.yaml`, `.config/ver.yml`, `.config/ver.jsonc`, `.config/ver.json`).  
verctl discovers the single `ver.*` file in `.config/` when `-c` is omitted and fails when two formats exist side by side.  
`.config/` is shared with the other ctl CLIs, and templates live in `.config/templates/`.  
There is no `verctl.toml`.

## Fragments

### Format

Fragments are `.changeset/*.md` with YAML fences (quoted or unquoted keys).
An optional `verctl:group` key or `_:` metadata block (`kind`, `scope`, `highlight`, `prerelease_only`, `supersedes`, `stable_summary`, `migration`) classifies entries under eight ordered headings (`Added`, `Changed`, `Performance`, `Fixed`, `Deprecated`, `Removed`, `Security`, `Breaking`).
Once one fragment in a section names a group, an ungrouped one goes under Changed.
`patch!` ships an API break as a patch: `semver` skips the package while the fragment is pending, and the entry goes under Breaking.
An optional `.changeset/RELEASE_HEADER.md` adds an editorial release summary and is consumed with the Version PR.
All generated Markdown (`CHANGELOG.md`, Version PR bodies, GitHub Releases, and `$GITHUB_STEP_SUMMARY`) renders declaratively from compile-time typed Askama templates, with minijinja for custom repository overrides.

### The first release

A new package starts at `0.0.0`.  
Its first fragment is a `patch`, so its first release is `0.0.1`.  
Moving to `0.1.0` or `1.0.0` is a separate operator decision, never the first fragment's bump.

`bump` and `check` refuse a `minor` or `major` fragment on a `0.0.0` package.  
Only the operator sets a package's `first_minor: true` in `.config/ver.toml`, which opens the package at `0.1.0`.  
`release` and `status` leave a package at `0.0.0` out, so a repo can adopt the release workflow before its first release.  
A crates.io package (standalone or Cargo workspace) at `0.0.0` joins the plan when crates.io lists `0.0.0` with no tag or when `--new` creates it, with no binary assets owed.  
A crate crates.io lacks first publishes through `verctl release --new`, which publishes a standalone package or a `0.0.0` workspace at `0.0.0`.  
`check registry` fails a standalone package that crates.io lacks at any other version, and a workspace member, which first publishes at the group's version, is exempt.

### Release candidates

Enter a prerelease train without editing `.config/ver.toml` by suffixing a fragment bump with `-<tag>` (such as `minor-rc` or `patch!-rc`).
You can also run `ver bump --prerelease <tag>` (`VERCTL_PRERELEASE`).
Once a manifest has `<base>-<tag>.<count>`, later fragments stay on `<tag>` automatically, and zero pending fragments are a no-op.
Promote back to stable with `ver bump --promote --pr` (`VERCTL_PROMOTE`, or `promote: true` on `release.yml`), or with a `<package>: promote` fragment.
Pass `--package <name>` (`VERCTL_PACKAGE`) to scope multi-package repos.
Static `prerelease: <tag>` in `.config/ver.toml` stays available for permanent prerelease channels, and must be removed before promoting.
`verctl instructions` contains the version rules and what each publisher does with a candidate.

## Changelog

Each section writes an ISO `YYYY-MM-DD` date (disable with `changelog.dates = false`) and a GitHub compare link when `origin` resolves, and each entry links the pull request or commit that added its fragment.
List maintainers and Apps in `changelog.internal_authors`.
Only an unlisted person whose pull request comes from a fork gets a byline.
Version PR bodies render a package bump table, lifted breaking changes and highlights, collapsible multi-package previews, and neutralized issue links (`refs #N`).
Customize templates with `changelog.template`, `proposal.template`, and `release_notes.template`.

## Release workflow

Consumers use verctl's reusable workflow (`.github/workflows/release.yml`, called from a thin caller), not changesets/action.  
Its steps run `ver <verb>` directly with settings in `env:`.

## Version PR

verctl never merges the Version PR or enables auto-merge on it: a release starts only when a person merges it.

`bump --pr` opens the Version PR against `GITHUB_REF_NAME`, else `VERCTL_DEFAULT_BRANCH`, else the branch `origin/HEAD` names.  
It fails before writing anything when none is set; it never guesses `main`.

`proposal.title` and `proposal.commit_message` in `.config/ver.toml` set the title and commit message.  
Unset or empty, the title is `chore(release): version packages` and the message is the title.  
The Version PR gets no label.

When no pending fragments remain and a token is set, `bump --pr` closes any open `verctl/release/<base>` pull request whose base commit is in `HEAD`'s history (`fetch-depth: 0` in CI) with a comment naming the base branch and `HEAD` commit.

### Checks on pull requests

`check [CHECK]...` runs `fragments`, `served`, `versions`, `registry`, and `trust`, each once, as named; bare `check` runs `fragments` and `served`, and `--all` (`-a`) runs every check.  
The PR comes from `verctl/release/<base>`, derived and never configured.  
On that branch, `check versions` replays the version step on the merge-base in place of the version comparison.  
It fails any change the replay does not make.  
The replay runs no lockfile owner and no `prepare.after` command.

Any other pull request fails when it adds a CHANGELOG section for a version.  
It also fails when it changes whether a package publishes without a fragment that bumps it above `none`.

`check registry` needs no token for its crate proofs: each crates.io crate the default branch already publishes under `.config/ver.toml` exists, lists every login `owners` names, and enforces crates.io `trustpub_only` unless `trusted_publishing_only = false` opts out.
It reports the newest version's trusted publishing as evidence.  
A crate only the pull request adds, enables publishing on, or brings under a new `.config/ver.toml` passes with a notice to run `verctl release bootstrap` once it lands, unless it is a standalone package at a version other than `0.0.0`, which fails.  
`check trust` needs an owner's token in `VERCTL_OWNER_TOKEN`.  
It proves that a trusted publisher entry names the repository and `release_workflow` (`release.yml` when omitted), and that crates.io enforces `trustpub_only` unless `trusted_publishing_only = false` opts out.

`check registry` also runs the release gate: on a `pull_request`, `pull_request_target`, or `merge_group` event it fails, naming each `<name>@<version>`, while a version the default branch has is not fully released, and it then needs `GITHUB_TOKEN`.  
It first waits for a `release_workflow` run at the default branch's tip, up to `--release-wait <SECONDS>` (`VERCTL_RELEASE_WAIT`, 1800).  
A pull request labelled `verctl: repair-release` passes the gate when it changes only release/CI plumbing (no fragments, manifests, lockfiles, changelogs, or source files).  
A pull request labelled `verctl: bypass-gate` bypasses the gate and no other proof; a merge group reads the label of its pull request through the API.  
Anywhere else the pending release is a notice, and `release` runs `registry` without the gate.  
`status` names the enforcement level of the default branch's rules: `merge queue`, `rulesets without a queue`, or `neither`, which has no `required_status_checks` rule and where the gate is reported and not enforced; without a token it shows the level as unknown.

## First publish

crates.io's trusted publishing cannot create a crate, so two operations do it locally, and `release bootstrap` is their shorthand.
`release --new` lets a local release create each crate crates.io lacks, with `VERCTL_REGISTRY_TOKEN`, which it requires, and every other upload uses the trusted-publishing token when both are set; CI refuses `--new` and `bootstrap`.
`release --stage-missing` (`VERCTL_STAGE_MISSING`, always set to `"true"` by `release.yml`) stages declared assets onto the mutable draft Release at HEAD when missing crates are the only proof failures.
When `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set and `--releases-only` is unset, it publishes eligible existing crates.io crates that do not depend on a missing crate via OIDC first, skipping missing crates and their dependents.
It creates no tag, writes a job summary to `$GITHUB_STEP_SUMMARY` and `staged=true` to `--github-output`, and exits zero with `awaiting-bootstrap`.  
It is the release: its proofs, its draft Release, and the tag the draft's publish creates, so a workspace member gets no tag of its own.  
`release trust [CRATE]...` lists each crate's entries, adds this repository's only when none matches, and enables crates.io `trustpub_only` unless `trusted_publishing_only = false` or `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) opts out, with `VERCTL_OWNER_TOKEN`, and never edits another entry.
`release bootstrap [CRATE]...` runs `release --new`, then `release trust` for each crate that run created, enabling `trustpub_only` on those new crates alone unless opted out; without `VERCTL_TRUSTED_PUBLISHING_TOKEN`, existing `trustpub_only` workspace crates and draft finalization are deferred to OIDC CI.
For npm-family packages (`bun`, `pnpm`, `npm`, `yarn`) targeting public npm, `release bootstrap` and `release trust` authenticate once interactively through npm browser login with no pre-minted token required.
They pack and validate tarballs, handle 2FA OTP browser challenges, wait for packument and `HEAD <dist.tarball>` visibility, and register GitHub Actions OIDC trusted publishers.
Subsequent CI releases publish via OIDC with keyless Sigstore v0.3 provenance automatically (`publish.provenance`: `"auto"` | `true` | `false`, `publish.auth`: `"auto"` | `"oidc"` | `"token"`, `publish.access`: `"public"` | `"restricted"`).
Stock crates.io uploads with a registry token package once via `cargo package` and upload directly over HTTP (`PUT <api>/crates/new`), reading real `Retry-After` headers without re-packaging on retry.  
It paces crates.io `PublishNew` (5 / 10m) and `PublishUpdate` (30 / 1m) bursts proactively, registers trusted publishing for created crates before any wait or fatal error, and syncs on pre-spent `429`s.  
It takes every option `release` takes, with the options after `bootstrap`, and it needs `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`, both checked before any write.  
With crate names, only those may be created.  
`--dry-run` (`-n`) lists what each would do: `release --new` and `release bootstrap` need no registry or owner token under it, only `GITHUB_TOKEN`, and `release trust --dry-run` still needs the owner's.  
`status --new` plans a crates.io `0.0.0` package (standalone or Cargo workspace) that crates.io lacks, for the workflow's plan job.  
No command takes a version to publish.

## Release

### HEAD is the release reference

`release` releases, from HEAD, every version HEAD's manifests contain whose release is incomplete, whichever commit set it.  
`status` lists those (registry, tag, published Release, assets unless `--skip-assets`) under `unreleased`.  
It needs `GITHUB_TOKEN` or `GH_TOKEN`.  
Without one, or when a lookup cannot run, it reports `unreleased` as not checked.

`status --github-output <file>` fetches the history and writes the `commits`, `pending`, `assets`, `declared`, `commit`, `has_assets`, `tag`, `matrix`, `version`, `packslip`, `packslip-attest`, `verctl-version`, and `crates-io` outputs.

`release` reports `nothing to release` when every release is complete.  
A version HEAD's manifests do not contain stays unreleased.  
A Release with declared assets is a draft until every asset is uploaded, and `release` run again publishes it.  
A hand-written workflow that runs `actions/publish` and then `actions/asset` runs `verctl release` again after its uploads.  
`--skip-assets` also publishes an existing draft without its assets.  
A release tag on a commit HEAD has only through a merge passes when the version there matches HEAD's.
A release tag on a commit that has no file at the package's path, such as one made before the version moved to a `VERSION` file, passes too, because the tag's name already says the version.

### Proofs and refusals

Before any upload, tag, or Release, `release` proves the release commit.  
The default branch contains it.  
The `.github/workflows/` tree at `GITHUB_SHA`, else HEAD, equals the one at the default branch's tip.

`--allow-off-default-branch` and `--allow-workflow-change` go past one, and the report lists it under `allowed`.  
Their variables are `VERCTL_ALLOW_OFF_DEFAULT_BRANCH` and `VERCTL_ALLOW_WORKFLOW_CHANGE`, and the `release.yml` inputs are `allow-off-default-branch` and `allow-workflow-change`.  
A check that cannot run refuses anyway.

Once something is left to release, and before the draft, `release` runs the checks `release_checks` names: `[registry, trust]` when omitted, `[]` for none.  
`trust` runs only with `VERCTL_OWNER_TOKEN`, and is reported as `skipped` otherwise.  
A failed check stops the run with nothing published.

`release --dry-run` (`-n`) makes every read the release makes, so it needs `GITHUB_TOKEN`, fails where the release would, and writes nothing.  
`--crates-io-api` (`VERCTL_CRATES_IO_API`) and `--crates-io-index` (`VERCTL_CRATES_IO_INDEX`) point the run at another crates.io, such as staging.  
Top-level `publish.before` and `publish.after` run repo-owned hooks before drafts/uploads and after all uploads succeed (before tag finalization), receiving `VERCTL_PUBLISH_PACKAGES` JSON (`name`, `version`, `path`, `publisher`) with credentials stripped.

`verctl release` fetches the default branch (that one ref, with history) only when `origin/<default>` is missing.  
It rewrites `origin/HEAD` only from `VERCTL_DEFAULT_BRANCH`.  
GitHub git HTTPS uses `x-access-token`, never Bearer, and never puts the token in the URL.

### Registry tokens and checks

`release` reads the registry token from `VERCTL_REGISTRY_TOKEN` or `VERCTL_TRUSTED_PUBLISHING_TOKEN`, never from a flag.  
It fails when both are set, unless `--new` is set locally.
In CI, `release` refuses `VERCTL_REGISTRY_TOKEN` for crates.io uploads and refuses `VERCTL_REGISTRY_TOKEN` for non-crates.io registries unless `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true`) is set.
Only the publisher and its registry `query` get the token, under `--registry-token-env` (`VERCTL_REGISTRY_TOKEN_ENV`, default `CARGO_REGISTRY_TOKEN`).  
No command verctl starts sees `GITHUB_TOKEN` or `GH_TOKEN`.  
`release.yml` enables crates.io OIDC automatically from `plan` (continuing on error so all-new crates can still stage) and passes `allow-static-registry-token` and `secrets.registry-token` to `verctl release`.

`release` checks the registry before and after each publisher.  
For a stock cargo package that publishes to crates.io, it reads the crates.io sparse index.  
Otherwise it runs the recipe's `query`.  
A listed version is `already`.

A publisher that exits zero while the registry never lists the version fails.  
Set `query` on a package or a `publishers` entry for another registry, and `query: []` to turn the check off.

When a workspace member depends on another published member of the same workspace and its upload passes `--locked` or `--frozen`, `release` passes `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on the first and only attempt.  
Workspace leaves, standalone crates, and unlocked uploads run without setting that variable.

`publish` as a mapping contains options of the package's publisher and keeps its registry check.  
`publish: {verify: false}` makes cargo upload with `--no-verify`, for a crate CI already packs on every commit to the default branch.  
`publish` as a list replaces the whole upload command.  
An option the publisher does not have fails the load.

## Tags and GitHub Releases

`tags.template` (default `v{version}`) names release tags.  
`{name}` makes one tag and one Release per package; without it, differing versions refuse.  
Each Release body renders declaratively from its CHANGELOG section with shifted headings, optional `release_notes.headline`, workspace package table, verification notes, and compare link.
The tag is created at HEAD and re-read; a tag that names another commit fails.

## Assets

### Package tarballs

An `assets` tarball contains the one `binary`.  
Set `assets.dir` and `assets.files` instead when it contains more (a second executable, a service unit, a licence).  
`release asset` packs `tar czf <asset> -C <dir> <files>` with `{triple}` and the other placeholders replaced.  
A target that ships other files, such as a tool built only on Linux, lists its own `files`, which replace `assets.files` for that target.
Built-in targets (`darwin-arm64`, `linux-x64`, `linux-arm64`, `linux-x64-musl`, `linux-arm64-musl`) fill in `runner`, `os`, `arch`, and `triple`; `.github/workflows/release.yml` runs `victor-software-house/actions/musl-tools` on Linux `-musl` legs.
A target that needs another toolchain sets its own `prepare` and `build`, which replace the shared ones for that target alone.
`release asset --prebuilt-self` (`VERCTL_PREBUILT_SELF`) packs the running verctl as `bin` for a target of the triple it was compiled for, and builds every other target.
It refuses a release of another version than its own, and a target that packs `files`.
`assets.generated` entries write files from a command's output into every tarball: `path` under the tarball's directory, and `run` with `{binary}` for the built or staged binary.
The load refuses a path outside the tarball, a component that is not plain ASCII, and a path that equals, contains, or sits under another path or a packed file.
A failing command fails `release asset`.

### Tarball names and the packslip

A target's tarball is `{bin}_{version}_{os}_{arch}.tar.gz`, with `macos` for `darwin`, or `{bin}_{version}_{os}_{arch}_musl.tar.gz` for the built-in `linux-x64-musl` and `linux-arm64-musl` targets.  
`assets.<target>.tarball` names its own when two custom targets share one os and arch.  
`assets.<target>.format` selects `tar.gz` (default), `zip`, or `raw`, and `assets.<target>.name` overrides the uploaded file name for any format.  
A `raw` target sets `file` (or `outputs` for multiple files from one build) inside the repository and stages each file without `tar` after rejecting symlinks.  
Setting `external: true` keeps a target in `declared` and Release completeness checks while omitting it from the `assets` build matrix, and `.github/workflows/release.yml` accepts `external-assets-artifact` and exposes `pending`.  
Setting `assets.attest` (`true`, `link`, or `false`) enables build provenance attestation in `.github/workflows/release.yml` even when `packslip` is omitted.  
Setting `macos_signing: app` or `installer` on a macOS target enables Developer ID signing, notarization, and Gatekeeper verification in `release asset`.  
Optional `info_plist` embeds an `Info.plist`, and optional `sign` overrides the signing argv.  
Two targets that render one name fail the load.

`packslip` is a mapping of `manifest`, `attest`, and `pubkey`, and each key is optional.  
`manifest` is the path of a committed packslip `release.toml` that git must track and that parses as TOML.  
`attest` is `true`, `link`, or `false`, and `true` when omitted.  
`pubkey` is the `release.pub` line that a key-signed release needs.  
`packslip: <path>` is refused with the mapping to write.  
Without `manifest`, the packslip lists `assets.bin` and no resource.  
With `packslip`, `packslip.sigstore.json` is a declared asset of the Release that carries the tarballs, signed by the reusable workflow's `publish` job, which needs `attestations: write` from the caller, as the asset jobs do.  
`release` uploads it from `--assets-dir` with the tarballs, and leaves the draft with a `draft <url> lacks packslip.sigstore.json` warning when it is missing.  
`assets.<target>.packslip` is a table copied unread into that target's `[[artifact]]` entry, such as `requires: { os_min: "11.0" }`, and the load refuses a `path` key in it.  
`release packslip` signs: it downloads the declared tarballs the draft has and `--assets-dir` lacks, writes the release.toml, runs `packslip create`, and verifies the bundle with `packslip verify`.  
It reads `--manifest`, `--tag`, `--release-version`, `--commit`, `--attest`, and `--assets-dir` from their `VERCTL_*` variables, and the key from `VERCTL_PACKSLIP_KEY` alone.  
With `true`, `publish` attests this run's tarballs first, with `link` each asset job attests its own, and with `false` nothing is attested or linked.  
`status --github-output` writes `packslip`, `packslip-attest`, `version`, and `commit` for the workflow.  
`actions/packslip` runs the attest step and the verb in a hand-written workflow.  
Without the key the signature is keyless, and it records the organization, repository, workflow, and tag in the public Sigstore log.  
A private repository passes the `packslip-key` secret, the text of the key file that `packslip keygen` writes, to sign with `--key --no-log` instead, and sets `packslip.pubkey`, which the verification needs, or the run fails before any request to GitHub.  
The served `ver` task installs packslip, so a caller needs a verctl pin with `release packslip` and a fresh `mise lock`.  
A consumer of a key-signed packslip sets the tool options `pubkey` (the `release.pub` line) and `allow_unlogged = true`.

### Vendored sets

`vendored.<name>` declares release assets built from someone else's source at its own `version`, for a mise `github:` tool.  
Fragments and `release` leave it alone.  
`status --vendored <name>` (`VERCTL_VENDORED`) plans it.  
A config that vendors may declare no packages.

`release asset <id> --vendored <name>` runs its `build` and packs `files` from `dir` into `archive` (default `{name}-{version}-{id}.tar.gz`).  
Unless `--dry-run`, it creates the `tag` Release when it is missing (default `{name}-{version}`, never marked latest).  
It then attaches the archive and its `.sha256`.

## Version files

`publisher: none` on a package releases it on GitHub only (tag, Release, assets), with no registry upload.  
A manifest that opts out needs none: `Cargo.toml` with `publish = false` or `[]`, or `package.json` with `"private": true`.  
verctl has no stock Python publisher, so a `pyproject.toml` package names its `publisher`, or `none`.  
One whose `project.dynamic` lists `version` fails, because its build backend sets the version.

A `go.mod` package keeps its version as `// vX.Y.Z` on the `module` line.  
With no publisher, it releases on GitHub only, and a v2 bump needs the `/v2` module path first.

A `VERSION` file contains only the version.  
A missing one in an existing directory reads as `0.0.0` until `bump` writes it.  
With no publisher it releases on GitHub only.

`marker: true` versions any one file, such as a reusable workflow, on its one `# version: X.Y.Z` line, and also releases on GitHub only.

Some files store a version in a form verctl cannot read, such as a Swift constant or an XcodeGen `project.yml`.  
Keep that package's version in a `VERSION` file, and move the other file in one of two ways:

- Generate it from a served template that reads `versions["<package>"]`.
- When a person edits it, list it under `pins` with a pattern, such as `MARKETING_VERSION: "{version}"`.

Never declare a `drivers` entry whose tasks rewrite that line with `sed` or another regular expression.  
Such a script repeats the match a pattern declares, without the boundary checks that keep a longer version from matching by its numeric head.

## Pins and templates

### Served templates

Prefer a template over a pin: a served file is generated, and a `pins` entry admits a file is hand-authored.  
A template declares its own target with top-level `{%- set … -%}` exports.

Commit it: one the repo neither tracks nor ignores fails the run, because rendering nothing would serve the stale file instead.  
An ignored one is disowned and left alone; one outside the source tree was never verctl's to render.

`render` rewrites those pins and renders every template at the versions on HEAD.  
`check` fails when a served file or a pin differs from that render, whether or not fragments are pending.  
`render` is the fix for both.  
A file that a template and a `pins` entry both claim fails `bump`, `check`, and `render` before any write.

### Served mise tasks

A served mise task execs the tool from `PATH`, never `"$(mise where <tool>)/<tool>"`.  
`mise where` resolves from the surrounding config, so it ignores the task's own `#MISE tools` pin.  
mise already puts that pin first on `PATH`.

Removing the `mise where` call is only safe together with rendering the pin.  
Otherwise the task freezes on whatever version the file happens to name.

### Version patterns

A `patterns.match` needs a boundary on each side of `{version}`.  
A side's literal is the text between `{version}` and the pattern's edge, on that side.

A side is bounded when its literal contains at least one character that is not a digit, `.`, `-`, or `+`.  
Under `whole_line: true`, the line start or end bounds the side, unless the literal on that side is made only of those four characters.

The character next to `{version}` must not be a digit, or a `.` with a digit beyond it: `v{version}.5x` would read `v1.2.3.5x` as 1.2.3.

The load refuses a pattern with an open side, so `0.1.1-rc1` fails to match rather than being half rewritten.  
A `?ref=v1.2.3-rc1` include fails too.

## Runners and CI

Machines are `runners` entries with `labels`, declared once and named by the jobs that run on them.  
A `ci` job takes `runners`, one check each.  
An `assets` target takes a single `runner`, because one tarball is one machine.  
Only `labels` reach `runs-on`; a name resolves against `runners` or fails.

verctl decides how many jobs there are; the workflow file decides where a fixed job runs.  
The release workflow's `plan`, `publish`, and `propose` jobs run on its `runner` input, a JSON label list that defaults to `["ubuntu-26.04"]`.  
It is never a `.config/ver.toml` key, and there is no `release` runner section.

## Docs and semver

verctl waits for no docs.rs build: a repository checks its docs build in pull request CI, before the release.

`semver` builds locked rustdoc JSON for each eligible 0.x patch crate and its baseline release git tag, then runs `cargo semver-checks --release-type minor` offline so only an API break fails.  
It skips a crate with a pending `minor`, `major`, or `patch!` fragment, or a minor the Version PR already moved.  
A crate at 1.0 or later fails: the rule covers 0.x.

## Steps and ecosystems

Declare named steps under `steps` with `task` (`mise run --raw <task>`) or `run`, plus optional `writes` and `check`.
Attach them at `version`, `verify`, or `released` via `at` or `packages[].at`, override a package's `lockfile` or `publish` block with a step name, or declare an ecosystem under `ecosystems`.

`version` and lockfile steps enforce `writes` on tracked and non-ignored untracked files and check parsed lockfiles against bumped versions.
`verify` steps run before any release side effect and may modify nothing.
`released` steps require `check` and report `<step>: already` when `check` exits zero.

Workspace packages publish in dependency order; non-publishing dependencies and Cargo cycles fail at load, while Bun cycles keep `.config/ver.toml` order.

## Stop conditions

Stop in any of these cases:

- a 0.x package gets `major`;
- verctl refuses a `0.0.0` package's bump;
- a fragment names a package that is not in `packages`.
