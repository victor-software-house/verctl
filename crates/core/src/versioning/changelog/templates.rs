//! Compile-time typed Askama templates for stock `CHANGELOG.md` sections,
//! Version PR bodies, GitHub Releases, and `$GITHUB_STEP_SUMMARY`, with a
//! single shared minijinja runtime adapter for optional repository overrides,
//! deterministic UTC date formatting, and closing-keyword neutralization.

use std::{
    env,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use askama::Template;
use bok::Builder;
use minijinja::Environment;
use serde::Serialize;

/// Render a user-supplied runtime minijinja override `template` directly from
/// a `Serialize` context without repeating field-by-field `context!{}` wiring.
pub(super) fn render_custom_template<T: Serialize>(
    name: &str,
    template: &str,
    ctx: &T,
) -> Result<String> {
    let mut env = Environment::new();
    env.add_template(name, template)
        .with_context(|| format!("parse {name} template"))?;
    let tmpl = env.get_template(name)?;
    tmpl.render(ctx).with_context(|| format!("render {name}"))
}

/// One semantic category block inside a `CHANGELOG.md` section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangelogGroupInput {
    /// Capitalized heading (for example `Breaking` or `Added`).
    pub heading: String,
    /// Rendered bullet lines belonging to this group.
    pub entries: Vec<String>,
}

/// Compile-time typed context rendered by
/// `templates/changelog-section.md.jinja` and serialized directly for custom
/// `changelog.template` overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Template)]
#[template(path = "changelog-section.md.jinja", escape = "none")]
pub struct ChangelogSectionInput<'a> {
    /// Package name.
    pub name: &'a str,
    /// Released version.
    pub version: &'a str,
    /// Optional ISO `YYYY-MM-DD` release date.
    pub date: Option<&'a str>,
    /// Optional GitHub compare URL (`.../compare/<prev>...<curr>`).
    pub compare_url: Option<&'a str>,
    /// Optional editorial release summary from `.changeset/RELEASE_HEADER.md`.
    pub summary: Option<&'a str>,
    /// Flat bullet lines when no entry declares a group or breaking mark.
    pub flat_entries: &'a [String],
    /// Ordered non-empty semantic groups when any entry is grouped or breaking.
    pub groups: &'a [ChangelogGroupInput],
}

/// Render a full `CHANGELOG.md` package section with the compiled stock
/// template.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_changelog_section(input: &ChangelogSectionInput<'_>) -> Result<String> {
    input.render().context("render changelog section")
}

/// Render a full `CHANGELOG.md` package section with a custom minijinja
/// `template`.
///
/// # Errors
///
/// Returns an error when `template` is invalid minijinja syntax or rendering
/// fails.
pub fn render_changelog_section_template(
    template: &str,
    input: &ChangelogSectionInput<'_>,
) -> Result<String> {
    render_custom_template("changelog-section", template, input)
}

/// Compile-time typed plain Version PR body context rendered by
/// `templates/version-pr-plain.md.jinja`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Template)]
#[template(path = "version-pr-plain.md.jinja", escape = "none")]
pub struct VersionPrBodyInput<'a> {
    /// Kept changelog text (empty when none exists or nothing fits).
    pub changelog: &'a str,
    /// Whether the changelog was truncated to stay within GitHub's pull
    /// request body limit.
    pub truncated: bool,
    /// Sorted, deduplicated package names promoted from a prerelease to
    /// stable.
    pub promoted: &'a [String],
}

/// One row of the Version PR package bump summary table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Builder)]
#[bok(no_to_builder)]
pub struct VersionPrPackageRow {
    /// Package name.
    pub name: String,
    /// Previous version.
    pub from: String,
    /// Planned version.
    pub to: String,
    /// Bump label (`major`, `minor`, `patch`, `promote`, `prerelease`).
    pub bump: String,
    /// Release stage or compatibility note (`stable`, `prerelease`,
    /// `promoting`, `breaking`).
    pub status: String,
}

/// One package's preview section inside a structured Version PR body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Builder)]
#[bok(no_to_builder)]
pub struct VersionPrSection {
    /// Package name.
    pub name: String,
    /// Previous version.
    pub from: String,
    /// Planned version.
    pub to: String,
    /// Rendered changelog section with closing keywords neutralized.
    pub body: String,
}

/// One candidate fragment replaced during prerelease promotion via
/// `_.supersedes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SupersededEntry {
    /// File stem of the superseded fragment.
    pub stem: String,
    /// File stem of the active fragment that superseded it.
    pub by_stem: String,
}

/// Prerelease promotion rollup audit shown in a collapsible `<details>` block
/// when candidate entries were superseded or omitted as `prerelease_only`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VersionPrRollup {
    /// Candidate entries retained in the stable notes.
    pub kept: usize,
    /// Candidate entries replaced via `_.supersedes`.
    pub superseded: usize,
    /// Candidate entries dropped via `_.prerelease_only`.
    pub prerelease_only: usize,
    /// Superseded fragment stems and the superseding fragment stems.
    pub superseded_fragments: Vec<SupersededEntry>,
    /// File stems omitted via `_.prerelease_only: true`.
    pub omitted_stems: Vec<String>,
}

impl VersionPrRollup {
    /// Whether any candidate entry was filtered out during promotion.
    #[must_use]
    pub const fn has_filtered(&self) -> bool {
        self.superseded > 0 || self.prerelease_only > 0
    }
}

/// Compile-time typed structured Version PR body context rendered by
/// `templates/version-pr.md.jinja` and serialized directly for custom
/// `proposal.template` overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Template)]
#[template(path = "version-pr.md.jinja", escape = "none")]
pub struct StructuredVersionPrInput<'a> {
    /// Optional banner line for prerelease or promotion mode.
    pub mode_banner: Option<&'a str>,
    /// Package bump summary rows.
    pub packages: &'a [VersionPrPackageRow],
    /// Lifted breaking-change bullets shown at the bottom for multi-package or
    /// truncated pull requests.
    pub breaking: &'a [String],
    /// Lifted highlight bullets shown above the changelog preview(s).
    pub highlights: &'a [String],
    /// Optional promotion rollup audit counts and filtered stems.
    pub rollup: Option<&'a VersionPrRollup>,
    /// Per-package neutralized changelog previews.
    pub sections: &'a [VersionPrSection],
    /// Stage-2 truncation: omit per-package previews while keeping summary
    /// tables and callouts.
    pub omit_details: bool,
    /// Whether content was truncated to fit GitHub's PR body limit.
    pub truncated: bool,
    /// Sorted, deduplicated package names promoted to stable.
    pub promoted: &'a [String],
}

impl StructuredVersionPrInput<'_> {
    /// Lift a dedicated `### Breaking Changes` section at the bottom only when
    /// per-package changelogs are collapsed (`sections.len() > 1`) or omitted
    /// by truncation, avoiding duplicate bullets on single-package inline PRs.
    #[must_use]
    pub const fn show_lifted_breaking(&self) -> bool {
        !self.breaking.is_empty() && (self.sections.len() > 1 || self.omit_details)
    }

    /// Return the promotion rollup audit only when at least one candidate
    /// entry was superseded or omitted as `prerelease_only`.
    #[must_use]
    pub fn filtered_rollup(&self) -> Option<&VersionPrRollup> {
        self.rollup.filter(|rollup| rollup.has_filtered())
    }
}

/// Render a plain Version PR body with the compiled stock template.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_version_pr_body(input: &VersionPrBodyInput<'_>) -> Result<String> {
    input.render().context("render version PR body")
}

/// Render a plain Version PR body with a custom minijinja `template`.
///
/// # Errors
///
/// Returns an error when `template` is invalid minijinja syntax or rendering
/// fails.
pub fn render_version_pr_body_template(
    template: &str,
    input: &VersionPrBodyInput<'_>,
) -> Result<String> {
    render_custom_template("version-pr", template, input)
}

/// Render a structured Version PR body with the compiled stock template.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_structured_version_pr_body(input: &StructuredVersionPrInput<'_>) -> Result<String> {
    input.render().context("render structured version PR body")
}

/// Render a structured Version PR body with a custom minijinja `template`.
///
/// # Errors
///
/// Returns an error when `template` is invalid minijinja syntax or rendering
/// fails.
pub fn render_structured_version_pr_body_template(
    template: &str,
    input: &StructuredVersionPrInput<'_>,
) -> Result<String> {
    render_custom_template("version-pr", template, input)
}

/// One package listed on a shared-tag GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GithubReleasePackage {
    /// Package name.
    pub name: String,
    /// Released version.
    pub version: String,
}

/// One package's heading-shifted changelog body inside a GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GithubReleaseSection {
    /// Package name.
    pub name: String,
    /// Released version.
    pub version: String,
    /// Heading-shifted changelog body without the outer `## <name> <version>`.
    pub body: String,
}

/// Compile-time typed context rendered by `templates/github-release.md.jinja`
/// and serialized directly for custom `release_notes.template` overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Template)]
#[template(path = "github-release.md.jinja", escape = "none")]
pub struct GithubReleaseInput<'a> {
    /// Optional editorial release summary paragraph.
    pub summary: Option<&'a str>,
    /// Optional promoted highlight bullets.
    pub highlights: &'a [String],
    /// Per-package changelog sections rendered declaratively by the template.
    pub sections: &'a [GithubReleaseSection],
    /// Packages covered by this Release tag.
    pub packages: &'a [GithubReleasePackage],
    /// Whether this Release attaches a signed `packslip.sigstore.json` bundle.
    pub has_packslip: bool,
    /// Whether this Release attaches declared binary assets.
    pub has_assets: bool,
    /// Optional full-changelog compare URL.
    pub compare_url: Option<&'a str>,
}

/// Render a GitHub Release body with the compiled stock template.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_github_release(input: &GithubReleaseInput<'_>) -> Result<String> {
    input.render().context("render GitHub Release body")
}

/// Render a GitHub Release body with a custom minijinja `template`.
///
/// # Errors
///
/// Returns an error when `template` is invalid minijinja syntax or rendering
/// fails.
pub fn render_github_release_template(
    template: &str,
    input: &GithubReleaseInput<'_>,
) -> Result<String> {
    render_custom_template("github-release", template, input)
}

/// Outcome discriminator exhaustively matched in
/// `templates/step-summary.md.jinja`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepSummaryOutcome {
    /// Staged draft Release awaiting local first-publish bootstrap.
    AwaitingBootstrap,
    /// Deferred existing `trustpub_only` crates to OIDC CI.
    DeferredToOidc,
    /// Completed release.
    Released,
}

/// One prerequisite crate published via OIDC during `--stage-missing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Builder)]
#[bok(no_to_builder)]
pub struct StepSummaryPrereq {
    /// Crate name.
    pub name: String,
    /// Published version.
    pub version: String,
}

/// One package row in a completed `$GITHUB_STEP_SUMMARY` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Builder)]
#[bok(no_to_builder)]
pub struct StepSummaryPackage {
    /// Package name.
    pub name: String,
    /// Published version.
    pub version: String,
    /// Publisher label.
    pub via: String,
    /// Optional row note (empty string when none).
    pub note: String,
}

/// Compile-time typed context rendered by `templates/step-summary.md.jinja`
/// for `$GITHUB_STEP_SUMMARY`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Template)]
#[template(path = "step-summary.md.jinja", escape = "none")]
pub struct StepSummaryInput<'a> {
    /// Release outcome rendered.
    pub outcome: StepSummaryOutcome,
    /// Release or draft URLs.
    pub releases: &'a [String],
    /// Prerequisite crates published via OIDC during staging.
    pub published_prereqs: &'a [StepSummaryPrereq],
    /// Crates missing from crates.io awaiting local bootstrap.
    pub awaiting_bootstrap: &'a [String],
    /// Published package rows for a completed release.
    pub packages: &'a [StepSummaryPackage],
}

/// Render a `$GITHUB_STEP_SUMMARY` Markdown report from the compiled stock
/// template, ending with a trailing newline for append-mode summary files.
///
/// # Errors
///
/// Returns an error when the stock template fails to format.
pub fn render_step_summary(input: &StepSummaryInput<'_>) -> Result<String> {
    let mut rendered = input.render().context("render step summary")?;
    rendered.push('\n');
    Ok(rendered)
}

/// Current UTC date formatted as ISO `YYYY-MM-DD`.
///
/// Reads `SOURCE_DATE_EPOCH` (Unix seconds) when set and valid so tests and
/// reproducible builds produce deterministic dates; otherwise reads
/// `SystemTime::now()`.
#[must_use]
pub fn utc_date_today() -> String {
    let seconds = env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| i64::try_from(duration.as_secs()).unwrap_or(0))
        });
    let days = seconds.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's proleptic Gregorian civil-date conversion from days since
/// `1970-01-01` (zero external crate dependencies).
const fn civil_from_days(days_since_epoch: i64) -> (i64, u64, u64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned();
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

/// Whether `text` is a valid calendar ISO `YYYY-MM-DD` date.
#[must_use]
pub fn is_valid_iso_date(text: &str) -> bool {
    parse_iso_date(text).is_some_and(|(year, month, day)| {
        let leap =
            (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return false,
        };
        (1..=max_day).contains(&day)
    })
}

fn parse_iso_date(text: &str) -> Option<(u32, u32, u32)> {
    let bytes = text.as_bytes();
    (bytes.len() == 10 && bytes.get(4) == Some(&b'-') && bytes.get(7) == Some(&b'-'))
        .then_some(())?;
    let year = text.get(..4)?.parse::<u32>().ok()?;
    let month = text.get(5..7)?.parse::<u32>().ok()?;
    let day = text.get(8..10)?.parse::<u32>().ok()?;
    Some((year, month, day))
}

/// GitHub auto-closing keywords neutralized inside Version PR descriptions so
/// merging a Version PR never closes issues prematurely.
const CLOSING_KEYWORDS: [&str; 9] = [
    "closes", "closed", "close", "fixes", "fixed", "fix", "resolves", "resolved", "resolve",
];

/// Rewrite GitHub issue-closing keywords (`closes #N`, `fixes #N`,
/// `resolves #N`, case-insensitive, optional `:`) to `refs #N` inside Version
/// PR body previews without touching `CHANGELOG.md`.
#[must_use]
pub fn neutralize_closing_keywords(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(tail) = text.get(index..) {
        let Some(ch) = tail.chars().next() else {
            break;
        };
        let prev_is_word = index
            .checked_sub(1)
            .and_then(|prev| bytes.get(prev))
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
        if !prev_is_word
            && let Some((keyword_len, issue_end)) = match_closing_ref(text, index)
            && let Some(suffix) = text.get(index + keyword_len..issue_end)
        {
            out.push_str("refs");
            out.push_str(suffix);
            index = issue_end;
            continue;
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn match_closing_ref(text: &str, start: usize) -> Option<(usize, usize)> {
    let tail = text.get(start..)?;
    let keyword_len = CLOSING_KEYWORDS.iter().find_map(|keyword| {
        let len = keyword.len();
        tail.get(..len)
            .filter(|prefix| prefix.eq_ignore_ascii_case(keyword))
            .map(|_| len)
    })?;
    let mut pos = start + keyword_len;
    let bytes = text.as_bytes();
    if bytes.get(pos) == Some(&b':') {
        pos += 1;
    }
    let ws_start = pos;
    while matches!(bytes.get(pos), Some(b' ' | b'\t')) {
        pos += 1;
    }
    if pos == ws_start {
        return None;
    }
    let issue_ref_end = match_issue_token(bytes, pos)?;
    Some((keyword_len, issue_ref_end))
}

const fn is_repo_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
}

fn match_issue_token(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    if bytes.get(pos) != Some(&b'#') {
        while bytes.get(pos).copied().is_some_and(is_repo_ident_byte) {
            pos += 1;
        }
        (bytes.get(pos) == Some(&b'/')).then_some(())?;
        pos += 1;
        while bytes.get(pos).copied().is_some_and(is_repo_ident_byte) {
            pos += 1;
        }
        (bytes.get(pos) == Some(&b'#')).then_some(())?;
    }
    pos += 1;
    let digits_start = pos;
    while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
        pos += 1;
    }
    (pos > digits_start).then_some(pos)
}
