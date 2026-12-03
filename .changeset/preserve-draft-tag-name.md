---
verctl: patch
---

Preserve `tag_name` when `write_draft_body` writes a stop record and when `finalize` publishes a draft.
Reuse existing `untagged-*` drafts whose title matches at HEAD instead of creating duplicate drafts across retries.
