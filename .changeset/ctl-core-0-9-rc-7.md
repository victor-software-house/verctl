---
verctl: patch
---

Build on ctl-core and ctl-fixture 0.9.0-rc.7.
Report output, JSON keys, exit codes, flags, and `$GITHUB_OUTPUT` lines stay the same.

With `GITHUB_ACTIONS=true`, a failing `ver` command also writes one `::error title=ver::` line to stderr after the error text, so the failure shows as an annotation on the run.
A failure under `--format json`, or any other machine format the command line names, adds no such line.

Error text written to a pipe or a file is not wrapped to a terminal width.
A pretty usage error now prints the same `Usage:` line as the help, such as `Usage: ver bump [OPTIONS]`, without the flags the user typed.
`ver completion` without a shell still exits 2, and its error now suggests the command for the running or login shell, under `parse.suggestions` in JSON.
