## REMOVED Requirements

### Requirement: The default branch freezes while a release is incomplete

**Reason**: Replaced by the `release-gate` capability with flat 5-variant `Gate` state and `"gate"` JSON field.
**Migration**: Read `"gate"` instead of `"freeze"` in JSON output and update `"state"` values (`open`, `blocked`, `advisory`, `bypassed`, `unavailable`).

### Requirement: The `verctl: unfreeze` label passes the freeze

**Reason**: Renamed to `verctl: bypass-gate` under `release-gate`.
**Migration**: Replace any `verctl: unfreeze` label with `verctl: bypass-gate`.

### Requirement: `status` names the enforcement tier

**Reason**: Moved to `release-gate` under `"enforcement"` in `status --format json`.
**Migration**: Read `"enforcement"` instead of `"tier"` in `status --format json`.
