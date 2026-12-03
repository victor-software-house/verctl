# Design: publish before and after hooks

## Decisions

### Pass the resolved package set via `VERCTL_PUBLISH_PACKAGES` JSON

Both `publish.before` and `publish.after` receive `VERCTL_PUBLISH_PACKAGES` as a JSON array of `{ name, version, path, publisher }` objects in the repository root with all GitHub and registry credentials stripped.

- Alternative considered: interpolate placeholders or append per-package flags to argv.
- Why it lost: a multi-package release has variable package counts, and JSON on an environment variable lets any language or mise task parse all fields without shell quoting bugs or argv length surprises.

### Run `publish.after` before finalizing the draft Release

`publish.after` runs once after all registry uploads finish (when none were deferred) and before publishing the draft Release into a tag. On failure, `verctl` writes a `verctl:stop` record onto the draft Release and exits non-zero.

- Alternative considered: run `publish.after` after publishing the draft Release and creating the tag.
- Why it lost: once the tag exists, `verctl release` treats the release as complete, so a retry after transient registry propagation delay would report nothing to release and never rerun `publish.after`.

### Override and disable path

Both `publish.before` and `publish.after` are optional and omitted by default; leaving them unset produces the exact previous release flow.
