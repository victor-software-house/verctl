---
"verctl": patch
---

Clear single-use npm web-auth OTP tokens after each completed HTTP call in `InteractiveStepMachine`.
Stops `ver release trust` from replaying the `GET /trust` OTP on `POST /trust`, which npm rejects with `401 Unauthorized` without challenge URLs.
