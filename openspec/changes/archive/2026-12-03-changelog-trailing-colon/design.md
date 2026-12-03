# Design: changelog trailing colon

## Decisions

### Place the reference before the trailing colon

When a fragment's first paragraph ends with a single prose colon, `summary_body` strips the trailing colon (and any space before it) and `changelog.jinja` emits `:` instead of `.` after the parenthesized link.

- Alternative considered: insert the link at the end of the first sentence before a later colon.
- Why it lost: a single-sentence introductory paragraph has no earlier sentence boundary, and stripping only the trailing prose colon keeps multi-sentence paragraphs predictable without brittle sentence segmentation.

### Preserve `::` and lone `:`

A summary ending in `::` (such as a Rust module path) or equal to `:` is not treated as an introductory prose colon.

- Alternative considered: treat any trailing `:` character as a prose colon.
- Why it lost: stripping one colon from `std::` produces `std:` and corrupts code identifiers, the same reason `summary_body` preserves `...`.

### Override and disable path

Repositories can override `crates/verctl-core/src/assets/changelog.jinja` through `.ctl/ver.yaml` changelog templates and read `summary`, `summary_body`, `summary_has_terminal`, and `summary_ends_with_colon` directly.
