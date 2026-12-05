//! Embedded default Markdown templates shipped with `verctl-core`.

/// Default single-entry changelog bullet template.
pub(crate) const RELEASE_TEMPLATE: &str = include_str!("assets/changelog.jinja");

/// Default dependency-update changelog bullet template.
pub(crate) const DEPENDENCY_TEMPLATE: &str = include_str!("assets/dependency-changelog.jinja");

/// Default full `CHANGELOG.md` package section template.
pub(crate) const CHANGELOG_SECTION_TEMPLATE: &str = include_str!("assets/changelog-section.jinja");

/// Default Version PR body template.
pub(crate) const VERSION_PR_TEMPLATE: &str = include_str!("assets/version-pr.jinja");

/// Default GitHub Release body template.
pub(crate) const GITHUB_RELEASE_TEMPLATE: &str = include_str!("assets/github-release.jinja");

/// Default GitHub Actions job summary (`$GITHUB_STEP_SUMMARY`) template.
pub(crate) const STEP_SUMMARY_TEMPLATE: &str = include_str!("assets/step-summary.jinja");
