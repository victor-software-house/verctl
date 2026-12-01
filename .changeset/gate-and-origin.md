---
verctl: patch!
---

Replace the release `freeze` model with `gate` and replace `held` booleans on registry and trust rows with typed `Origin`.

- Rename module `verctl::freeze` to `verctl::gate`, flatten `Freeze` and remove `Stance` into five-variant `gate::Gate` (`open`, `blocked`, `advisory`, `bypassed`, `unavailable`), and rename `Tier` to `gate::Enforcement`.
- Rename JSON keys `"freeze"` to `"gate"` on `check registry` and `"tier"` to `"enforcement"` on `status`, and rename the bypass label from `verctl: unfreeze` to `verctl: bypass-gate`.
- Replace `Crate.held`, `RegistryRow.held`, and `TrustRow.held` booleans with `Origin` (`default-branch`, `post-tag-member`, `pull-request`), serialized as `"origin"`.
