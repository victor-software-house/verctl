## MODIFIED Requirements

### Requirement: A member upload passes the cooldown for its own siblings

When a workspace member has a publish-ordering dependency on another published workspace member and its upload command passes `--locked` or `--frozen`, verctl SHALL pass `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on the first and only publish attempt.
A workspace leaf member, a standalone package, and any upload without `--locked` or `--frozen` SHALL run without setting `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`.

#### Scenario: A sibling published seconds earlier

- **WHEN** `release` publishes `ctl-text` and then `ctl-layout`, which depends on `ctl-text`, with `--locked`
- **THEN** `ctl-text` runs once without `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`
- **AND** `ctl-layout` runs once with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`

#### Scenario: A publisher without --locked

- **WHEN** a `publish` command passes neither `--locked` nor `--frozen` for `ctl-layout`
- **THEN** `ctl-layout` runs once without `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`

#### Scenario: A third-party crate too new

- **WHEN** a workspace leaf crate with no workspace sibling dependency publishes under a three-day cooldown
- **THEN** it runs without `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE`, so Cargo enforces the cooldown on third-party crates

#### Scenario: A publisher under --frozen

- **WHEN** a `publish` command passes `--frozen` for `ctl-layout`, which depends on workspace member `ctl-text`
- **THEN** `ctl-layout` runs once with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`
