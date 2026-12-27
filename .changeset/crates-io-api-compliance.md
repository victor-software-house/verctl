---
verctl: patch
---

Request `GET /api/v1/crates/{name}?include=` in `crates_io_trustpub_only` to skip unused `versions`, `keywords`, and `categories` payloads and match the 2027-02-01 crates.io API change.
Expand `verctl-registry`'s crates.io OpenAPI 3.1 contract check to verify `include`, `per_page`, `sort`, pagination `meta` fields, and `PUT /api/v1/crates/new` response schemas.
