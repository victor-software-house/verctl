# Tasks

The pull request's CI verifies every compile, format, lint, and test task.
This change is one part of [release-state-machine](../release-state-machine/tasks.md).
That change records the operator's decisions in its section 0 and releases 0.8.0 in its section 5.
Tasks keep the numbers they had there.

State notes refreshed against `main` (`0.9.8`) on 2026-12-04.

## 1. Blocks and built-ins

- [x] 1.1 The Manifest, Lockfile, Artifact, and Registry blocks exist. Cargo and bun providers cover version, dependents, lockfile refresh through the owner, lockfile check by parsing, publish order, and registry query.
  - 2026-12-04, shipped across `0.8.x` and `VER-096` (`building-blocks`, `dependent-requirement-rewrites`, `crates-io-direct-upload`).

## 2. The release state machine

- [ ] 2.3 bun publishes through `bun pm pack`, the packed-manifest inspection, and verctl's registry client with `auth: token`. Proof: the built-in-ecosystems bun scenarios pass against a local npm-compatible registry.
  - 2026-12-04, not started.

## 6. Patches after 0.8.0

- [ ] 6.1 `auth: oidc` for crates.io and npm; proof: the built-in-ecosystems OIDC scenarios pass, and one real crates.io release runs with no `CARGO_REGISTRY_TOKEN` secret.
  - 2026-12-04, partly shipped: crates.io trusted publishing works in `release.yml` via `crates-io-trusted-publishing` and direct upload (`crates-io-direct-upload`). Remaining: npm OIDC exchange and `auth: oidc` config key.
- [ ] 6.2 `provenance: true`, staged publish, and `release bootstrap` in the bun registry client; proof: one real bun-release version publishes with provenance through `verctl release`, and bun-release is archived.
  - 2026-12-04, not started.
- [ ] 6.4 The built-in `mise-pin` step, and `MISE_LOCKED_VERIFY_PROVENANCE=1` on `mise install --locked` in the served CI workflow. Proof: the built-in-ecosystems pin scenarios pass. A consumer's lock regenerated after 0.8.x records `provenance = "github-attestations"`. That consumer's CI install passes with the variable set.
  - 2026-12-04, not started.
- [x] 6.5 A first publish works beside trusted publishing (`publish-new` input in `release.yml` and `verctl release --publish-new`, shipping `openspec/specs/publish-new/spec.md`).
  - 2026-12-04, shipped in `0.9.x`.
