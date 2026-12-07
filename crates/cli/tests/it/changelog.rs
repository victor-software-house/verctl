//! The stock and override templates make release entries. They also make
//! dependency lists.

use indoc::indoc;
use rstest::rstest;
use verctl::changelog;
use verctl::changelog::{
    Commit, Dependency, PullRequest, ReleaseInput, render_dependencies, render_release,
};

use crate::common::Suite;
use crate::versions;

fn internal_pr() -> PullRequest {
    PullRequest {
        number: 12,
        url: "https://github.com/org/repo/pull/12".into(),
        user: Some("ext".into()),
        user_url: Some("https://github.com/ext".into()),
        external_author: false,
    }
}

fn external_pr() -> PullRequest {
    PullRequest {
        external_author: true,
        ..internal_pr()
    }
}

fn commit() -> Commit {
    Commit {
        short: "96fb0bc".into(),
        url: "https://github.com/org/repo/commit/96fb0bc".into(),
    }
}

fn release_input(
    summary: &str,
    continuations: &[&str],
    pull_request: Option<PullRequest>,
    commit: Option<Commit>,
) -> ReleaseInput {
    ReleaseInput {
        summary: summary.into(),
        continuations: continuations
            .iter()
            .map(|line| (*line).to_owned())
            .collect(),
        pull_request,
        commit,
    }
}

#[rstest]
#[case::internal_pr_no_byline(
    release_input("Restore mise.toml", &[], Some(internal_pr()), Some(commit())),
    &["ext"],
    "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::external_pr_byline(
    release_input("Restore mise.toml", &[], Some(external_pr()), None),
    &["owner"],
    "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12) by [@ext](https://github.com/ext))."
)]
#[case::commit_when_no_pr(
    release_input("Restore mise.toml", &[], None, Some(commit())),
    &[],
    "- Restore mise.toml ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc))."
)]
#[case::bare_period_plus_continuation(
    release_input("Restore mise.toml", &["More detail.", ""], None, None),
    &[],
    indoc! {"
        - Restore mise.toml.
          More detail."
    }
)]
#[case::blank_line_between_continuations_stays_blank(
    release_input("Restore mise.toml", &["More detail.", "", "- A list."], Some(internal_pr()), None),
    &[],
    indoc! {"
        - Restore mise.toml ([#12](https://github.com/org/repo/pull/12)).
          More detail.

          - A list."
    }
)]
#[case::wrapped_summary_link_after_last_line(
    release_input(
        indoc! {"
            Restore the config file
            when it is missing."},
        &[],
        Some(internal_pr()),
        None,
    ),
    &[],
    indoc! {"
        - Restore the config file
          when it is missing ([#12](https://github.com/org/repo/pull/12))."
    }
)]
#[case::summary_already_terminal(
    release_input("Restore mise.toml.", &[], None, None),
    &[],
    "- Restore mise.toml."
)]
#[case::question_is_terminal(
    release_input("Ship it?", &[], None, None),
    &[],
    "- Ship it?"
)]
#[case::bang_is_terminal(
    release_input("Ship it!", &[], None, None),
    &[],
    "- Ship it!"
)]
#[case::empty_login_is_not_external(
    release_input(
        "Restore mise.toml",
        &[],
        Some(PullRequest {
            number: 12,
            url: "https://github.com/org/repo/pull/12".into(),
            user: None,
            user_url: None,
            external_author: true,
        }),
        None,
    ),
    &["owner"],
    "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::pr_after_terminal_period_keeps_one_period(
    release_input("Restore mise.toml.", &[], Some(internal_pr()), None),
    &[],
    "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::commit_after_terminal_period_keeps_one_period(
    release_input("Restore mise.toml.", &[], None, Some(commit())),
    &[],
    "- Restore mise.toml ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc))."
)]
#[case::pr_after_ellipsis_keeps_ellipsis(
    release_input("Wait for it...", &[], Some(internal_pr()), None),
    &[],
    "- Wait for it... ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::pr_after_question_keeps_question_mark(
    release_input("Ship it?", &[], Some(internal_pr()), None),
    &[],
    "- Ship it? ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::pr_wins_over_commit(
    release_input("Restore mise.toml", &[], Some(internal_pr()), Some(commit())),
    &[],
    "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::pr_before_trailing_colon_with_list_continuation(
    release_input("Fix two bugs:", &["", "- First bug.", "- Second bug."], Some(internal_pr()), None),
    &[],
    indoc! {"
        - Fix two bugs ([#12](https://github.com/org/repo/pull/12)):

          - First bug.
          - Second bug."
    }
)]
#[case::commit_before_trailing_colon(
    release_input("Fix two bugs:", &[], None, Some(commit())),
    &[],
    "- Fix two bugs ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc)):"
)]
#[case::bare_summary_trailing_colon_adds_no_period(
    release_input("Fix two bugs:", &[], None, None),
    &[],
    "- Fix two bugs:"
)]
#[case::double_colon_stays_intact_before_pr(
    release_input("Drop std::", &[], Some(internal_pr()), None),
    &[],
    "- Drop std:: ([#12](https://github.com/org/repo/pull/12))."
)]
#[case::emoji_shortcode_colon_stays_intact_before_pr(
    release_input("Ship it :tada:", &[], Some(internal_pr()), None),
    &[],
    "- Ship it :tada: ([#12](https://github.com/org/repo/pull/12))."
)]
fn release_template_renders_entry(
    #[case] input: ReleaseInput,
    #[case] authors: &[&str],
    #[case] expected: &str,
) {
    let authors: Vec<String> = authors.iter().map(|author| (*author).to_owned()).collect();
    let input = if authors.is_empty() { input } else { input.with_author_filter(&authors) };
    let rendered = render_release(&input).expect("render release");
    assert_eq!(rendered, expected);
}

#[test]
fn override_template_is_used() {
    let rendered = changelog::render_release_template(
        "{{ summary }}\n",
        &ReleaseInput {
            summary: "plain".into(),
            continuations: vec![],
            pull_request: None,
            commit: None,
        },
    )
    .expect("render");
    assert_eq!(rendered, "plain");
}

#[test]
fn invalid_template_fails() {
    let error = changelog::render_release_template(
        "{% if %}",
        &ReleaseInput {
            summary: "x".into(),
            continuations: vec![],
            pull_request: None,
            commit: None,
        },
    )
    .expect_err("bad template");
    assert!(format!("{error:#}").contains("parse"), "{error:#}");
}

#[rstest]
#[case::two_crates(
    &[("left", "1.2.3"), ("right", "4.5.6")],
    indoc! {"
        - Updated dependencies:
          - left@1.2.3
          - right@4.5.6
    "}
)]
#[case::one_crate(
    &[("only", "0.1.0")],
    indoc! {"
        - Updated dependencies:
          - only@0.1.0
    "}
)]
#[case::empty_list(
    &[],
    indoc! {"
        - Updated dependencies:
    "}
)]
fn dependency_template_renders_list(#[case] deps: &[(&str, &str)], #[case] expected: &str) {
    let deps: Vec<Dependency> = deps
        .iter()
        .map(|(pkg, version)| Dependency {
            name: (*pkg).to_owned(),
            new_version: (*version).to_owned(),
        })
        .collect();
    let rendered = render_dependencies(&deps).expect("render dependencies");
    assert_eq!(rendered, expected);
}

/// Hand-added dated and compare-linked CHANGELOG headings fail on
/// non-Version PRs like plain headings.
#[test]
fn a_pull_request_that_adds_dated_and_linked_changelog_sections_fails() {
    let suite = Suite::new("versions-changelog-add-dated-linked");
    let repo = versions::repo_with_origin_main(&suite, "dated-linked", "1.0.0");
    versions::write_changelog(
        repo.root(),
        indoc! {"
            # Changelog

            ## demo [1.0.2](https://github.com/org/repo/compare/v1.0.1...v1.0.2) - 2026-12-06

            - Compare-linked fix.

            ## 1.0.1 - 2026-12-05

            - Dated fix.
        "},
    );
    let (passed, text) = versions::run(versions::check_cmd(repo.path()));
    assert!(!passed, "{text}");
    insta::assert_snapshot!(text, @"
    ver: this pull request makes 2 change(s) only the Version PR may make:
    CHANGELOG.md: adds the section for 1.0.1, which only the Version PR writes
    CHANGELOG.md: adds the section for 1.0.2, which only the Version PR writes
    ");
}
