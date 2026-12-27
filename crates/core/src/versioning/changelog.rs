use anyhow::{Context, Result};
use askama::Template;
use bok::With;
use serde::Serialize;

mod templates;

use templates::render_custom_template;
pub use templates::{
    ChangelogGroupInput, ChangelogSectionInput, GithubReleaseInput, GithubReleasePackage,
    GithubReleaseSection, StepSummaryInput, StepSummaryOutcome, StepSummaryPackage,
    StepSummaryPrereq, StructuredVersionPrInput, SupersededEntry, VersionPrBodyInput,
    VersionPrPackageRow, VersionPrRollup, VersionPrSection, is_valid_iso_date,
    neutralize_closing_keywords, render_changelog_section, render_changelog_section_template,
    render_github_release, render_github_release_template, render_step_summary,
    render_structured_version_pr_body, render_structured_version_pr_body_template,
    render_version_pr_body, render_version_pr_body_template, utc_date_today,
};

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

impl PullRequest {
    /// External author `(login, profile_url)` when this pull request earns a
    /// contributor credit.
    #[must_use]
    pub fn external_credit(&self) -> Option<(&str, &str)> {
        if !self.external_author {
            return None;
        }
        Some((self.user.as_deref()?, self.user_url.as_deref()?))
    }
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
#[derive(Debug, Clone, With)]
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

/// Structured single-entry context supporting optional subsystem scopes,
/// merged pull request links (from superseded candidate fragments), and
/// migration instructions.
#[derive(Debug, Clone, Default, With)]
pub struct ReleaseEntryInput {
    /// Optional subsystem prefix rendered bold before the summary.
    pub scope: Option<String>,
    /// The fragment's first paragraph.
    pub summary: String,
    /// Fragment body lines after the first paragraph.
    pub continuations: Vec<String>,
    /// Pull requests linked at the end of the summary line.
    pub pull_requests: Vec<PullRequest>,
    /// Commits linked when no pull request is known.
    pub commits: Vec<Commit>,
    /// Optional migration guide lines rendered indented beneath the bullet.
    pub migration: Vec<String>,
}

impl From<&ReleaseInput> for ReleaseEntryInput {
    fn from(input: &ReleaseInput) -> Self {
        Self {
            scope: None,
            summary: input.summary.clone(),
            continuations: input.continuations.clone(),
            pull_requests: input.pull_request.iter().cloned().collect(),
            commits: input.commit.iter().cloned().collect(),
            migration: Vec::new(),
        }
    }
}

/// Compile-time typed context rendered by `templates/changelog-entry.md.jinja`
/// and serialized directly for custom minijinja overrides.
#[derive(Debug, Serialize, Template)]
#[template(path = "changelog-entry.md.jinja", escape = "none")]
struct ChangelogEntryTemplate<'a> {
    scope: Option<&'a str>,
    summary: &'a str,
    continuations: &'a [String],
    pull_request: Option<&'a PullRequest>,
    pull_requests: &'a [PullRequest],
    commit: Option<&'a Commit>,
    commits: &'a [Commit],
    migration: &'a [String],
    summary_body: &'a str,
    summary_before_colon: &'a str,
    summary_has_terminal: bool,
    summary_ends_with_colon: bool,
}

impl<'a> ChangelogEntryTemplate<'a> {
    fn from_input(input: &'a ReleaseEntryInput) -> Self {
        Self {
            scope: input.scope.as_deref(),
            summary: &input.summary,
            continuations: &input.continuations,
            pull_request: input.pull_requests.first(),
            pull_requests: &input.pull_requests,
            commit: input.commits.first(),
            commits: &input.commits,
            migration: &input.migration,
            summary_body: summary_body(&input.summary),
            summary_before_colon: summary_before_colon(&input.summary),
            summary_has_terminal: summary_has_terminal(&input.summary),
            summary_ends_with_colon: summary_ends_with_colon(&input.summary),
        }
    }

    fn lead_text(&self) -> &str {
        if self.pull_requests.is_empty() && self.commits.is_empty() {
            self.summary
        } else if self.summary_ends_with_colon {
            self.summary_before_colon
        } else {
            self.summary_body
        }
    }

    const fn reference_punct(&self) -> &'static str {
        if self.summary_ends_with_colon { ":" } else { "." }
    }
}

/// Compile-time typed context rendered by
/// `templates/dependency-changelog.md.jinja`.
#[derive(Debug, Template)]
#[template(path = "dependency-changelog.md.jinja", escape = "none")]
struct DependencyChangelogTemplate<'a> {
    dependencies: &'a [Dependency],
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

/// Renders `input` with the compiled stock release template.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_release(input: &ReleaseInput) -> Result<String> {
    render_release_entry(&ReleaseEntryInput::from(input))
}

/// Renders `input` with a custom minijinja `template` instead of the stock
/// release template.
///
/// # Errors
///
/// Returns an error when `template` is not valid minijinja syntax, or when
/// rendering it fails, for example on an unknown filter or a failed call.
pub fn render_release_template(template: &str, input: &ReleaseInput) -> Result<String> {
    render_release_entry_template(template, &ReleaseEntryInput::from(input))
}

/// Renders a structured [`ReleaseEntryInput`] with the compiled stock bullet
/// template.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_release_entry(input: &ReleaseEntryInput) -> Result<String> {
    ChangelogEntryTemplate::from_input(input)
        .render()
        .context("render changelog")
}

/// Renders a structured [`ReleaseEntryInput`] with a custom minijinja
/// `template`.
///
/// # Errors
///
/// Returns an error when `template` is invalid minijinja syntax or fails to
/// render.
pub fn render_release_entry_template(template: &str, input: &ReleaseEntryInput) -> Result<String> {
    render_custom_template(
        "changelog",
        template,
        &ChangelogEntryTemplate::from_input(input),
    )
}

/// Renders the `Updated dependencies:` entry for `dependencies`.
///
/// # Errors
///
/// Returns an error when the compiled dependency template fails to format.
pub fn render_dependencies(dependencies: &[Dependency]) -> Result<String> {
    let mut rendered = DependencyChangelogTemplate { dependencies }
        .render()
        .context("render dependency changelog")?;
    rendered.push('\n');
    Ok(rendered)
}
