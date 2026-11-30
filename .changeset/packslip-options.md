---
verctl: patch!
---

`packslip` in `.ctl/ver.yaml` is a mapping of `manifest` and `attest`, and the path form `packslip: <path>` is refused.
Write `packslip: { manifest: <path> }`.
`attest` is `true`, `link`, or `false`, and `true` when omitted.
It decides whether the `publish` job attests the tarballs, each asset job attests its own, or nothing is attested.

An asset target may set `packslip`, a table that verctl copies unread into that target's entry of the packslip, such as a host minimum.
`assets.generated` writes files from a command's output, such as a usage spec, and packs them beside the binary in every tarball.

`verctl release packslip` replaces `verctl release sign`, with no alias.
It signs keyless without `VERCTL_PACKSLIP_KEY` and with the key when it is set, and it finds the tarballs on the draft itself.
`--uploaded` and the plan's `uploaded` output are gone, and the plan writes `packslip-attest`.
The reusable workflow no longer runs the `jdx/packslip` action, and `actions/packslip` signs from a hand-written workflow.
