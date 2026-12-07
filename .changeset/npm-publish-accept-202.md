---
verctl: patch
---

Treat `202 Accepted` responses from `PUT /<package>` as successful publishes in `npm_publish` so async and staged npm publishes proceed to visibility polling and trusted-publisher registration.
