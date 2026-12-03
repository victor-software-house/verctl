# Proposal: changelog trailing colon

## Motivation

When a fragment's first paragraph introduces a bullet list and ends with a colon, the stock changelog template rendered the pull request or commit link after the colon and appended a full stop, such as `- Fix two bugs: ([#12](...)).`.
Three 0.8.0 fragments had to be reworded to avoid that punctuation error.
This change implements `VER-106`.

## Changes

- Keep `summary_body` unchanged for custom override templates, and expose `summary_ends_with_colon` and `summary_before_colon` in the changelog template context (preserving `::`, lone `:`, and `:shortcode:` tokens).
- Treat a single trailing prose colon as terminal in `summary_has_terminal` so bare entries ending in `:` add no trailing period.
- Render `summary_before_colon` and a closing `:` after the reference in `crates/verctl-core/src/assets/changelog.jinja` when `summary_ends_with_colon` is true.
- Document `summary_ends_with_colon` and `summary_before_colon` in `.ctl/operator/instructions.md.jinja` and `crates/verctl/src/instructions.md`.
- Add integration test cases in `crates/verctl/tests/it/changelog.rs`.
