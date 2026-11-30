---
verctl: patch
---

The reusable release workflow checks the pinned verctl with `verctl status --min-version 0.8.6-rc.14` in its plan job, in place of a shell comparison.
A verctl that predates `--min-version` fails there on clap's unexpected-argument error.
The plan job then installs the planned verctl from the caller's lock in one command, so a lock without the `packslip:victor-software-house/verctl` entry still fails before any asset job.
