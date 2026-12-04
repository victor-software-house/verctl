---
verctl: patch
---

Add native macOS Developer ID signing, notarization, and post-build verification (`macos_signing`, `info_plist`, `sign`) for release assets and wire `actions/macos-signing` lifecycle inputs into `.github/workflows/release.yml`.
