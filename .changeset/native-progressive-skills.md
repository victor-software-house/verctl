---
verctl: patch!
---

Replace `ver instructions` and Askama skill templates with `ctl-core` 0.9.0-rc.9 native `ver skill` and `ver describe`.
Drop `askama` from the CLI crate and ship the short `SKILL.md` stub in release tarballs via packslip.
Help output adapts for coding agents, and bad flags suggest close matches.
