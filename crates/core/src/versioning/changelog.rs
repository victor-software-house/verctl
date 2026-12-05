use anyhow::{Context, Result};
use minijinja::{Environment, context};
use serde::Serialize;

use crate::assets::{DEPENDENCY_TEMPLATE, RELEASE_TEMPLATE, VERSION_PR_TEMPLATE};

/// A pull request an entry links to.
#[derive(Debug, Clone, Serialize)]
pub struct PullRequest {
    /// The pull request number.
    pub number: u64,
    /// Link to the pull request.
    pub url: String,
    /// The author's login.
    pub user: Option<String>,
    /// Link to the author's profile.
    pub user_url: Option<String>,
    /// The author is outside `internal_authors`, so the entry credits them by
    /// name.
    pub external_author: bool,
}

/// A commit an entry links to when no pull request is known.
#[derive(Debug, Clone, Serialize)]
pub struct Commit {
    /// Abbreviated commit SHA.
    pub short: String,
    /// Link to the commit.
    pub url: String,
}

/// A dependency whose version changed.
#[derive(Debug, Clone, Serialize)]
pub struct Dependency {
    /// The package name.
    pub name: String,
    /// The version the dependency was bumped to.
    pub new_version: String,
}

/// The data one fragment contributes to a release entry.
#[derive(Debug, Clone)]
pub struct ReleaseInput {
    /// The fragment's first paragraph: every line before the first blank one.
    pub summary: String,
    /// Fragment body lines after the first paragraph, starting with the blank
    /// line that ends it, indented under the entry.
    pub continuations: Vec<String>,
    /// The pull request that added the fragment.
    pub pull_request: Option<PullRequest>,
    /// The commit that added the fragment, linked when no pull request is
    /// known.
    pub commit: Option<Commit>,
}

impl ReleaseInput {
    /// Marks the pull request as externally authored unless its author is in
    /// `internal_authors`.
    #[must_use]
    pub fn with_author_filter(mut self, internal_authors: &[String]) -> Self {
        if let Some(pr) = &mut self.pull_request {
            let login = pr.user.as_deref().unwrap_or("");
            pr.external_author =
                !login.is_empty() && !internal_authors.iter().any(|name| name == login);
        }
        self
    }
}

/// Whether the summary ends with a single prose colon.
///
/// A lone `:`, a double colon (`::`), or a `:shortcode:` token stays intact
/// instead of being treated as an introductory colon.
fn summary_ends_with_colon(summary: &str) -> bool {
    let summary = summary.trim_end();
    if summary.len() <= 1 || !summary.ends_with(':') || summary.ends_with("::") {
        return false;
    }
    let last = summary
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or(summary);
    !(last.len() > 2 && last.starts_with(':'))
}

/// The summary text before its trailing prose colon, trimmed of trailing space.
fn summary_before_colon(summary: &str) -> &str {
    let summary = summary.trim_end();
    if summary_ends_with_colon(summary) {
        summary.strip_suffix(':').unwrap_or(summary).trim_end()
    } else {
        summary_body(summary)
    }
}

/// Whether the summary already ends in `.`, `!`, `?`, or a single prose `:`.
#[must_use]
pub fn summary_has_terminal(summary: &str) -> bool {
    summary_ends_with_colon(summary)
        || summary
            .trim_end()
            .chars()
            .next_back()
            .is_some_and(|ch| matches!(ch, '.' | '!' | '?'))
}

/// The summary a reference follows, with one trailing period removed.
///
/// The entry then ends `… ([#12](url)).` with a single period, never
/// `…. ([#12](url)).`. An ellipsis (`...`) stays whole, since dropping one dot
/// would leave `..`.
#[must_use]
pub fn summary_body(summary: &str) -> &str {
    let summary = summary.trim_end();
    if summary.ends_with("..") {
        return summary;
    }
    summary.strip_suffix('.').unwrap_or(summary)
}

/// Renders `input` with the stock release template.
///
/// # Errors
///
/// Returns an error when the stock template fails to render, which a test
/// guards against.
pub fn render_release(input: &ReleaseInput) -> Result<String> {
    render_release_template(RELEASE_TEMPLATE, input)
}

/// Renders `input` with `template` instead of the stock release template.
///
/// # Errors
///
/// Returns an error when `template` is not valid minijinja syntax, or when
/// rendering it fails, for example on an unknown filter or a failed call.
pub fn render_release_template(template: &str, input: &ReleaseInput) -> Result<String> {
    let mut env = Environment::new();
    env.add_template("changelog", template)
        .context("parse changelog template")?;
    let tmpl = env.get_template("changelog")?;
    let rendered = tmpl
        .render(context! {
            summary => input.summary,
            continuations => input.continuations,
            pull_request => input.pull_request,
            commit => input.commit,
            summary_body => summary_body(&input.summary),
            summary_before_colon => summary_before_colon(&input.summary),
            summary_has_terminal => summary_has_terminal(&input.summary),
            summary_ends_with_colon => summary_ends_with_colon(&input.summary),
        })
        .context("render changelog")?;
    Ok(rendered)
}

/// Renders the `Updated dependencies:` entry for `dependencies`.
///
/// # Errors
///
/// Returns an error when the built-in dependency template fails to parse or
/// render, which a test guards against.
pub fn render_dependencies(dependencies: &[Dependency]) -> Result<String> {
    let mut env = Environment::new();
    env.add_template("deps", DEPENDENCY_TEMPLATE)
        .context("parse dependency template")?;
    let tmpl = env.get_template("deps")?;
    tmpl.render(context! { dependencies => dependencies })
        .context("render dependency changelog")
}

/// Typed context rendered into the Version PR body via `version-pr.jinja`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionPrBodyInput<'a> {
    /// Kept changelog text (empty when none exists or nothing fits).
    pub changelog: &'a str,
    /// Whether the changelog was truncated to stay within GitHub's pull
    /// request body limit.
    pub truncated: bool,
    /// Sorted, deduplicated package names graduating from a prerelease to
    /// stable.
    pub graduated: &'a [String],
}

/// Renders `input` with the stock Version PR body template.
///
/// # Errors
///
/// Returns an error when the stock template fails to parse or render.
pub fn render_version_pr_body(input: &VersionPrBodyInput<'_>) -> Result<String> {
    render_version_pr_body_template(VERSION_PR_TEMPLATE, input)
}

/// Renders `input` with a custom minijinja `template` for the Version PR body.
///
/// # Errors
///
/// Returns an error when `template` is invalid minijinja syntax or rendering
/// fails.
pub fn render_version_pr_body_template(
    template: &str,
    input: &VersionPrBodyInput<'_>,
) -> Result<String> {
    let mut env = Environment::new();
    env.add_template("version-pr", template)
        .context("parse version PR template")?;
    let tmpl = env.get_template("version-pr")?;
    tmpl.render(context! {
        changelog => input.changelog,
        truncated => input.truncated,
        graduated => input.graduated,
    })
    .context("render version PR body")
}
