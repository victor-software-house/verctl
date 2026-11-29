---
verctl: patch
---

Sign a private repository's packslip with a key and no transparency-log entry.
The reusable release workflow takes an optional `packslip-key` secret, the secret key text from `packslip keygen`.
With it, the `publish` job signs with `packslip create --key --no-log` and attests the tarballs, in place of the keyless step; without it, nothing changes.
A consumer's mise config sets `pubkey` and `allow_unlogged = true`.
