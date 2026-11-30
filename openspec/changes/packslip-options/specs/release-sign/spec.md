## REMOVED Requirements

### Requirement: release sign signs with the key from VERCTL_PACKSLIP_KEY

**Reason**: `release packslip` signs keyless or with the key, under the name of the signature it makes.
**Migration**: a hand-written workflow that runs `release sign` runs `release packslip` with the same variables.

### Requirement: release sign leaves no key file

**Reason**: `release packslip` keeps the rule under its own requirement.
**Migration**: none.
