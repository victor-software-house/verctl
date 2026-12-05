---
"verctl": patch
---

Add a package-manager-agnostic npm registry client in `verctl-registry` supporting `bun`, `pnpm`, `npm`, and `yarn` tarball packing.
The client validates packed manifests, checks packument and tarball `HEAD` readiness, uploads directly over HTTP, exchanges GitHub Actions OIDC tokens, signs keyless Sigstore v0.3 provenance bundles, and verifies upstream npm `OpenAPI` 3.1 specs.
`verctl release bootstrap` and `verctl release trust` now support npm packages interactively through browser web login and 2FA OTP recovery with no pre-minted static token required.
