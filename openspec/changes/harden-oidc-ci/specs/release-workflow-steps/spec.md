## REMOVED Requirements

### Requirement: No token is minted for a first publish without the registry token

**Reason**: `publish-new` is removed from `release.yml` and crates.io uploads in CI never use `secrets.registry-token`.
**Migration**: Remove `publish-new` and `secrets.registry-token` from crates.io callers of `release.yml` and run `verctl release bootstrap` locally to create new crates.
