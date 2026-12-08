---
"verctl": patch
---

Revoke temporary npm web-login tokens best-effort on `NpmWebSession` exit via `DELETE /-/user/token/<token>`.
Caller-supplied tokens are untouched, `2xx`/`401`/`404`/`405`/`501` exit silently, and unexpected failures only emit a redacted warning without failing the command.
