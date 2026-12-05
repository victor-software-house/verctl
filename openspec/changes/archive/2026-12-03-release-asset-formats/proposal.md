# Proposal

## Motivation

`verctl` currently restricts release assets to `.tar.gz` archives built by `tar czf`.
[`verctl-core/src/config.rs`][config] rejects any target filename that does not end in `.tar.gz`, and [`verctl-release/src/assets.rs`][assets] always invokes `tar czf`.

Real repositories ship platform-native installers and packages beside or instead of tarballs.
Common examples are signed macOS `.pkg` and `.dmg` installers, Windows `.msi` and `.zip` archives, Linux `.deb` and `.rpm` packages, and prebuilt artifacts produced in a signing environment with credentials outside the generic build matrix.

Because `verctl` cannot declare or stage non-tarball or externally signed assets, repositories that ship `.pkg` installers fall back to hand-written shell scripts that run `gh release create --draft`, poll the GitHub Releases API until the draft indexes, and then invoke `verctl release`.
GitHub immutable Releases reject asset uploads after publish, so those repositories lose `verctl`'s draft-to-publish orchestration, exact-SHA checks, and resume-on-rerun behavior.

Queue row: [VER-170][ver-170].

## Changes

1. Add an explicit `format` enum (`tar.gz`, `zip`, `raw`, default `tar.gz`) to [`AssetTarget`][config] so existing configs stay valid without edits.
2. Add `name` on [`AssetTarget`][config] for any plain release asset filename (with `{bin}`, `{version}`, `{os}`, `{arch}`, `{id}` placeholders), keeping `tarball` as a validated `.tar.gz`-only alias for existing configs.
3. Add `file` on [`AssetTarget`][config] for `format: raw` targets so `verctl release asset <id>` verifies and stages an already-packaged file (such as `build/App.pkg`) without running `tar czf`.
4. Add `external` (`bool`, default `false`) on [`AssetTarget`][config] for assets built in a repository-owned job (for example, a signing and notarization job in a protected GitHub environment).
   `verctl status --github-output` omits external targets from the build `matrix` while keeping their asset names in `declared`, so `verctl release --assets-dir` uploads them into the draft Release and gates publish on every declared asset.
5. Set `Content-Type` by asset extension in [`verctl-github`][github] during `upload_asset` instead of sending one generic header for every format.
6. Expose `released`, `tag`, and `version` outputs on [`.github/workflows/release.yml`][release-yml] so downstream post-release jobs (such as Homebrew cask or formula dispatches) consume `verctl`'s outputs without a hand-written plan script.
7. Update all operator surfaces together per the bundle contract: [`src/instructions.md`][instructions], [`skills/verctl/SKILL.md`][skill], [`README.md`][readme], rustdoc, and a `.changeset/` fragment.

[assets]: ../../../../crates/release/src/assets.rs
[config]: ../../../../crates/core/src/config.rs
[github]: ../../../../crates/github/src/lib.rs
[instructions]: ../../../../crates/cli/templates/instructions.md.jinja
[readme]: ../../../../README.md
[release-yml]: ../../../../.github/workflows/release.yml
[skill]: ../../../../crates/cli/templates/SKILL.md.jinja
[ver-170]: ../../../../tasks.yaml
