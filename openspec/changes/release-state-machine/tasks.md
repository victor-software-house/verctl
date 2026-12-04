# Tasks

The pull request's CI verifies every compile, format, lint, and test task.

On 2026-11-09 the operator limited 0.8.0 to the breaks that can be built soon.
The larger rewrites ship later in increments (operator, 2026-11-09).

The 0.8.0 slices are the changes [version-pr-proposal](../archive/2026-12-01-version-pr-proposal/proposal.md), [command-renames](../archive/2026-12-01-command-renames/proposal.md), [served-file-check](../archive/2026-11-10-served-file-check/proposal.md), and [release-commit-proofs](../archive/2026-11-10-release-commit-proofs/proposal.md), plus queue row [VER-036][queue].

Section 5 releases 0.8.0.
Sections 1 to 3 and 6 moved to six parts, which keep the task numbers.
The parts are [derived-release-state](../archive/2026-12-01-derived-release-state/tasks.md), [release-completion](../archive/2026-12-01-release-completion/tasks.md), [`version-pr-identity`](../archive/2026-12-01-version-pr-identity/tasks.md), [version-pr-content](../archive/2026-11-10-version-pr-content/tasks.md), [building-blocks](../archive/2026-12-03-building-blocks/tasks.md), and [built-in-ecosystems](../built-in-ecosystems/tasks.md).

0.4.0 to 0.7.4 shipped from `main` before this change.
The parts of it they carried are checked in each part with their evidence.
[audit.md](audit.md) lists the state of every breaking item.

State notes refreshed against `main` (`0.9.8`) on 2026-12-04.

## 0. Decide

- [x] 0.1 The operator answers the open decisions in proposal.md.
  Proof: each answer is recorded on queue row [VER-011][queue] with `mise run q edit <row> -n …`.
  This change is updated where an answer differs from the recommendation.
  - 2026-10-12 (UTC), all eight approved as recommended, recorded in a note on [VER-011][queue]. Decision 8 (0.4.0 from `next`) is superseded by what shipped on `main`.
- [x] 0.2 The held branch `feat/011-refresh-lockfile` is deleted unpushed once 0.1 is recorded; proof: `git branch --list feat/011-refresh-lockfile` prints nothing
  - 2026-11-09, `git branch --list feat/011-refresh-lockfile` and `git ls-remote origin refs/heads/feat/011-refresh-lockfile` print nothing.
- [x] 0.3 Release branch strategy settled on `main` (0.8.0 and 0.9.x shipped from `main`, with prerelease candidates when breaking changes land).

## 4. Config, served files, docs

- [ ] 4.1 The final schema: every removed key refused with its replacement, every struct refusing unknown keys, every name resolved at load.
  Proof: the release-config scenarios pass.
  - 2026-12-04, partly shipped: strict ctl-core `Input` parsing, `steps`, `at`, `ecosystems`, and `proposal` shipped; `prepare.version_label` is refused with its replacement. Remaining: retire legacy `prepare`, `drivers`, and `publishers` once consumers migrate.
- [ ] 4.2 `templates.rs` renders through `ctl_core::served`, with the `tags` map and the mount line in the context. `render` replaced `pin`, and operator docs and example workflows are served templates. Proof: served bytes stay identical and `check` fails on a hand-edited served file.
  - 2026-12-04, partly shipped: `render` replaced `pin`, operator docs and example workflows render from `.ctl/templates/`, and `check` fails on hand-edited served files. Remaining: migrate `templates.rs` to `ctl_core::served` if `.ctl/templates/` is retained.
- [ ] 4.3 AGENTS.md, README.md, `src/instructions.md`, the operator skill, and `docs/served-files.md` describe only the final schema. The instructions and the operator skill hold one rule.
  Whether a release publishes is read at its release commit, so a later `publish = false` does not cancel a merged version. Proof: `cargo test operator_docs` passes and no document names a removed key or command.
  - 2026-12-04, partly shipped: operator docs and skill render from one shared `Surface` checked by `operator_docs`. Remaining: drop legacy config key references after task 4.1 retires them.

## 5. Release 0.8.0

- [x] 5.1 `release.yml` replaced `version-pr.yml` and `publish.yml` in this repository, and the asset and publish jobs attest each archive through `actions/attest-build-provenance` and packslip signing.
  - 2026-12-04, shipped in 0.8.x and verified across 0.9.x self-releases.
- [x] 5.2 0.8.0 shipped from `main`, with `verctl check` validating the Version PR, draft Releases uploading assets before publishing, and reruns reporting completed transitions as `already`.
  - 2026-12-04, shipped in 0.8.0 and exercised through 0.9.8.
- [ ] 5.3 Downstream ctl repositories (`qctl`, `forkctl`, `ctl-core`, `unixd`, `yamled`) finish dropping legacy `prepare` keys once task 4.1 retires them.
  - 2026-12-04, all five already release through 0.8.x/0.9.x; remaining cleanup is removing legacy `prepare` blocks.

## 7. Close

- [ ] 7.1 Archive superseded rows whose causes shipped (`VER-013`, `VER-016`, `VER-020`, `VER-029`, `VER-030`, `VER-031`, `VER-033`, `VER-034`, `VER-035`, `VER-036`, `VER-038`, `VER-010`, and `VER-028` once decided).
  Proof: `mise run q check` passes.
- [ ] 7.2 Archive this change and queue row [VER-011][queue] after `built-in-ecosystems` (`VER-097`) and task 4.1 finish; proof: `openspec validate --specs` passes.

[queue]: ../../../tasks.yaml
