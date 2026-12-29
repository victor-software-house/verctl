---
verctl: patch
---

Fall back from `HEAD` `405` or `501` to `GET` with `Range: bytes=0-0` during npm tarball readiness probes without reading response bodies.
Authenticate GitHub Packages (`https://npm.pkg.github.com`) readiness checks with the resolved GitHub token, and never forward it to other registries.
