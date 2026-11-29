---
verctl: patch
---

Sign a private repository's packslip with a key and no transparency-log entry.
The reusable release workflow takes an optional `packslip-key` secret, the secret key text from `packslip keygen`.
With it, the `publish` job attests the tarballs it built and runs the new `verctl release sign` in place of the keyless step; without it, nothing changes.
`release sign` reads the key from `VERCTL_PACKSLIP_KEY` alone, downloads the tarballs the draft holds, and runs `packslip create --key --no-log` over every tarball.
The served `ver` task now installs packslip 1.11.5 through mise's `packslip:` backend, so a caller that moves to this release runs `mise lock`.
A consumer's mise config sets `pubkey` and `allow_unlogged = true`.
