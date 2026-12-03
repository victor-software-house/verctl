//! The stock and override templates make release entries. They also make
//! dependency lists.

use indoc::indoc;
use verctl::changelog;
use verctl::changelog::{
    Commit, Dependency, PullRequest, ReleaseInput, render_dependencies, render_release,
};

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

struct ReleaseCase {
    name: &'static str,
    input: ReleaseInput,
    authors: &'static [&'static str],
    expected: &'static str,
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per template variation; a table, not logic"
)]
fn release_template_varies_by_data() {
    let cases = [
        ReleaseCase {
            name: "internal pr, no byline",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: Some(commit()),
            },
            authors: &["ext"],
            expected: "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "external pr, byline",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec![],
                pull_request: Some(external_pr()),
                commit: None,
            },
            authors: &["owner"],
            expected: "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12) by [@ext](https://github.com/ext)).",
        },
        ReleaseCase {
            name: "commit when there is no pr",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec![],
                pull_request: None,
                commit: Some(commit()),
            },
            authors: &[],
            expected: "- Restore mise.toml ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc)).",
        },
        ReleaseCase {
            name: "bare period plus continuation",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec!["More detail.".into(), String::new()],
                pull_request: None,
                commit: None,
            },
            authors: &[],
            expected: indoc! {"
                - Restore mise.toml.
                  More detail."
            },
        },
        ReleaseCase {
            name: "a blank line between continuations stays blank",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec!["More detail.".into(), String::new(), "- A list.".into()],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: indoc! {"
                - Restore mise.toml ([#12](https://github.com/org/repo/pull/12)).
                  More detail.

                  - A list."
            },
        },
        ReleaseCase {
            name: "a wrapped summary takes the link after its last line",
            input: ReleaseInput {
                summary: indoc! {"
                    Restore the config file
                    when it is missing."}
                .into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: indoc! {"
                - Restore the config file
                  when it is missing ([#12](https://github.com/org/repo/pull/12))."
            },
        },
        ReleaseCase {
            name: "summary already terminal",
            input: ReleaseInput {
                summary: "Restore mise.toml.".into(),
                continuations: vec![],
                pull_request: None,
                commit: None,
            },
            authors: &[],
            expected: "- Restore mise.toml.",
        },
        ReleaseCase {
            name: "question is terminal",
            input: ReleaseInput {
                summary: "Ship it?".into(),
                continuations: vec![],
                pull_request: None,
                commit: None,
            },
            authors: &[],
            expected: "- Ship it?",
        },
        ReleaseCase {
            name: "bang is terminal",
            input: ReleaseInput {
                summary: "Ship it!".into(),
                continuations: vec![],
                pull_request: None,
                commit: None,
            },
            authors: &[],
            expected: "- Ship it!",
        },
        ReleaseCase {
            name: "empty login is not external",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec![],
                pull_request: Some(PullRequest {
                    number: 12,
                    url: "https://github.com/org/repo/pull/12".into(),
                    user: None,
                    user_url: None,
                    external_author: true,
                }),
                commit: None,
            },
            authors: &["owner"],
            expected: "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "pr after a terminal period keeps one period",
            input: ReleaseInput {
                summary: "Restore mise.toml.".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "commit after a terminal period keeps one period",
            input: ReleaseInput {
                summary: "Restore mise.toml.".into(),
                continuations: vec![],
                pull_request: None,
                commit: Some(commit()),
            },
            authors: &[],
            expected: "- Restore mise.toml ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc)).",
        },
        ReleaseCase {
            name: "pr after an ellipsis keeps the ellipsis",
            input: ReleaseInput {
                summary: "Wait for it...".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: "- Wait for it... ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "pr after a question keeps the question mark",
            input: ReleaseInput {
                summary: "Ship it?".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: "- Ship it? ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "pr wins over commit",
            input: ReleaseInput {
                summary: "Restore mise.toml".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: Some(commit()),
            },
            authors: &[],
            expected: "- Restore mise.toml ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "pr lands before a trailing colon with list continuation",
            input: ReleaseInput {
                summary: "Fix two bugs:".into(),
                continuations: vec![String::new(), "- First bug.".into(), "- Second bug.".into()],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: indoc! {"
                - Fix two bugs ([#12](https://github.com/org/repo/pull/12)):

                  - First bug.
                  - Second bug."
            },
        },
        ReleaseCase {
            name: "commit lands before a trailing colon",
            input: ReleaseInput {
                summary: "Fix two bugs:".into(),
                continuations: vec![],
                pull_request: None,
                commit: Some(commit()),
            },
            authors: &[],
            expected: "- Fix two bugs ([`96fb0bc`](https://github.com/org/repo/commit/96fb0bc)):",
        },
        ReleaseCase {
            name: "bare summary ending in a colon adds no trailing period",
            input: ReleaseInput {
                summary: "Fix two bugs:".into(),
                continuations: vec![],
                pull_request: None,
                commit: None,
            },
            authors: &[],
            expected: "- Fix two bugs:",
        },
        ReleaseCase {
            name: "double colon stays intact before a pr reference",
            input: ReleaseInput {
                summary: "Drop std::".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: "- Drop std:: ([#12](https://github.com/org/repo/pull/12)).",
        },
        ReleaseCase {
            name: "emoji shortcode colon stays intact before a pr reference",
            input: ReleaseInput {
                summary: "Ship it :tada:".into(),
                continuations: vec![],
                pull_request: Some(internal_pr()),
                commit: None,
            },
            authors: &[],
            expected: "- Ship it :tada: ([#12](https://github.com/org/repo/pull/12)).",
        },
    ];

    for ReleaseCase {
        name,
        input,
        authors,
        expected,
    } in cases
    {
        let authors: Vec<String> = authors.iter().map(|author| (*author).to_owned()).collect();
        let input = if authors.is_empty() {
            input
        } else {
            input.with_author_filter(&authors)
        };
        let rendered = render_release(&input).expect(name);
        assert_eq!(rendered, expected, "{name}");
    }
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

struct DepsCase {
    name: &'static str,
    deps: &'static [(&'static str, &'static str)],
    expected: &'static str,
}

#[test]
fn dependency_template_varies_by_data() {
    let cases = [
        DepsCase {
            name: "two crates",
            deps: &[("left", "1.2.3"), ("right", "4.5.6")],
            expected: indoc! {"
                - Updated dependencies:
                  - left@1.2.3
                  - right@4.5.6
            "},
        },
        DepsCase {
            name: "one crate",
            deps: &[("only", "0.1.0")],
            expected: indoc! {"
                - Updated dependencies:
                  - only@0.1.0
            "},
        },
        DepsCase {
            name: "empty list",
            deps: &[],
            expected: indoc! {"
                - Updated dependencies:
            "},
        },
    ];
    for DepsCase {
        name,
        deps,
        expected,
    } in cases
    {
        let deps: Vec<Dependency> = deps
            .iter()
            .map(|(pkg, version)| Dependency {
                name: (*pkg).to_owned(),
                new_version: (*version).to_owned(),
            })
            .collect();
        let rendered = render_dependencies(&deps).expect(name);
        assert_eq!(rendered, expected, "{name}");
    }
}
