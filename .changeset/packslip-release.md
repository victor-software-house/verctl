---
verctl: patch!
---

Publish a signed packslip with each Release that has assets.
Set `packslip` in `.ctl/ver.yaml` to a committed packslip `release.toml`, and the Release also carries `packslip.sigstore.json`, which the reusable workflow's `publish` job signs with `jdx/packslip`.
An asset target may set `tarball`, its file name template, so a glibc and a musl build of one os and arch write different files, and its own `prepare` and `build`.
`status --github-output` writes `uploaded`, the declared tarballs the Release already holds, with `packslip`, `version` and `commit`.
`release asset --prebuilt-triple` packs a prebuilt binary only for a target of that triple.
This breaks callers of the reusable workflow: the `publish` job requests `attestations: write`, so a caller that moves its pin to this release grants it.
