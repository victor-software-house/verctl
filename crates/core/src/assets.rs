//! Embedded default changelog templates shipped with `verctl-core`.

/// Default release changelog section template.
pub(crate) const RELEASE_TEMPLATE: &str = include_str!("assets/changelog.jinja");

/// Default dependency-update changelog section template.
pub(crate) const DEPENDENCY_TEMPLATE: &str = include_str!("assets/dependency-changelog.jinja");
