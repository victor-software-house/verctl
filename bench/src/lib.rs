//! Shared deterministic fixtures for `verctl-bench`.

use std::hint::black_box;
use std::path::Path;

use indoc::{formatdoc, indoc};
use verctl_core::changelog::{
    Dependency, PullRequest, ReleaseInput, render_dependencies, render_release,
};
use verctl_core::config::Config;
use verctl_core::fragment::parse_str;

/// Realistic multi-package `.config/ver.toml` input for config parse+validate.
#[must_use]
pub fn setup_config_toml() -> String {
    indoc! {r#"
        [[packages]]
        name = "demo-core"
        path = "crates/core/Cargo.toml"
        publish = "cargo"

        [[packages]]
        name = "demo-cli"
        path = "crates/cli/Cargo.toml"
        publish = "cargo"

        [patterns.core-req]
        match = 'demo-core = { path = "crates/core", version = "={version}" }'
        occurrences = "once"

        [[pins]]
        file = "Cargo.toml"
        package = "demo-core"
        patterns = ["core-req"]
    "#}
    .to_owned()
}

/// Parses and validates a `.config/ver.toml` payload through `Config::parse`.
///
/// # Panics
///
/// Panics if the static fixture fails to parse or validate.
#[must_use]
pub fn parse_config(toml_body: &str) -> usize {
    let config = Config::parse_as(Path::new(".config/ver.toml"), toml_body)
        .unwrap_or_else(|err| panic!("parse_as failed: {err}"));
    black_box(config.packages.len())
}

/// Builds 20 realistic Changesets fragment bodies for parse benchmarks.
#[must_use]
pub fn setup_fragments() -> Vec<String> {
    (0..20_usize)
        .map(|i| {
            formatdoc! {r#"
                ---
                "demo-core": patch
                "demo-cli": minor
                "verctl:group": added
                ---

                Add deterministic benchmark scenario {i} covering multi-package bumps.
            "#}
        })
        .collect()
}

/// Parses every fragment in `raw_fragments`.
///
/// # Panics
///
/// Panics if any static fragment fails to parse.
#[must_use]
pub fn parse_fragments(raw_fragments: &[String]) -> usize {
    let mut total = 0_usize;
    for (idx, body) in raw_fragments.iter().enumerate() {
        let frag = parse_str(body, format!(".changeset/frag-{idx}.md"))
            .unwrap_or_else(|err| panic!("parse_str failed: {err}"));
        total = total.saturating_add(frag.packages.len());
    }
    black_box(total)
}

/// Builds a batch of release inputs and dependency bumps for Jinja rendering.
#[must_use]
pub fn setup_changelog_inputs() -> (Vec<ReleaseInput>, Vec<Dependency>) {
    let releases = (0..15_usize)
        .map(|i| ReleaseInput {
            summary: format!("Ship release automation improvement {i}."),
            continuations: vec![
                String::new(),
                format!("Covers multi-crate workspace step {i}."),
            ],
            pull_request: Some(PullRequest {
                number: 100 + u64::try_from(i).unwrap_or(0),
                url: format!("https://github.com/example/demo/pull/{}", 100 + i),
                user: Some("contributor".to_owned()),
                user_url: Some("https://github.com/contributor".to_owned()),
                external_author: i % 3 == 0,
            }),
            commit: None,
        })
        .collect();
    let deps = vec![
        Dependency {
            name: "demo-core".to_owned(),
            new_version: "0.9.0".to_owned(),
        },
        Dependency {
            name: "demo-git".to_owned(),
            new_version: "0.9.0".to_owned(),
        },
    ];
    (releases, deps)
}

/// Renders all release entries and dependency summaries through `MiniJinja`.
///
/// # Panics
///
/// Panics if template rendering fails.
#[must_use]
pub fn render_changelog_batch(inputs: &(Vec<ReleaseInput>, Vec<Dependency>)) -> usize {
    let mut bytes = 0_usize;
    for entry in &inputs.0 {
        let rendered = render_release(entry).unwrap_or_else(|err| panic!("render_release: {err}"));
        bytes = bytes.saturating_add(rendered.len());
    }
    let deps_md =
        render_dependencies(&inputs.1).unwrap_or_else(|err| panic!("render_dependencies: {err}"));
    bytes = bytes.saturating_add(deps_md.len());
    black_box(bytes)
}
