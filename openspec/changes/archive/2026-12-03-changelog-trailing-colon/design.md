# Design: changelog trailing colon

## Decisions

### Place the reference before the trailing colon

When a fragment's first paragraph ends with a single prose colon, `summary_before_colon` strips the trailing colon (and any space before it) while `summary_body` stays unchanged for custom override templates, and `changelog.jinja` emits `:` instead of `.` after the parenthesized link.

- Alternative considered: strip the trailing colon inside `summary_body` directly.
- Why it lost: a custom override template written to the prior `summary_body` contract does not read `summary_ends_with_colon` and would drop the colon altogether.

### Preserve `::`, lone `:`, and `:shortcode:`

A summary ending in `::` (such as a Rust module path), equal to `:`, or ending in a `:name:` emoji shortcode is not treated as an introductory prose colon.

- Alternative considered: treat any trailing `:` character as a prose colon.
- Why it lost: stripping one colon from `std::` or `:tada:` corrupts identifiers and shortcodes, the same reason `summary_body` preserves `...`.

### Override and disable path

Repositories can override `crates/verctl-core/src/assets/changelog.jinja` through `.ctl/ver.yaml` changelog templates and read `summary`, `summary_body`, `summary_before_colon`, `summary_has_terminal`, and `summary_ends_with_colon` directly.
