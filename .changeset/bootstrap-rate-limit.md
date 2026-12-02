---
verctl: patch
---

Proactively pace crates.io `PublishNew` (5 / 10m) and `PublishUpdate` (30 / 1m) bursts using a local leaky bucket.
During `verctl release bootstrap`, register trusted publishing for created crates before every wait or fatal upload stop, and sync the bucket on pre-spent `429`s via `verctl_core::http_date::parse_prefix`.
