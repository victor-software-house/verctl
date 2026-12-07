use std::path::Path;

use indoc::indoc;

use super::{render_instructions, render_skill};
use crate::{forge, git, release, templates};

const EXAMPLE_MISE: &str = "examples/mise.toml";
const EXPECTED_COMMANDS: [&str; 11] = [
    "instructions",
    "skill",
    "init",
    "status",
    "check",
    "bump",
    "release",
    "render",
    "ci",
    "semver",
    "completion",
];

fn command_names(markdown: &str) -> Vec<&str> {
    markdown
        .lines()
        .skip_while(|line| *line != "## Commands")
        .skip(1)
        .skip_while(|line| {
            line.is_empty() || line.starts_with("| Command") || line.starts_with("|:--")
        })
        .take_while(|line| line.starts_with("| `"))
        .filter_map(|line| line.strip_prefix("| `")?.split('`').next())
        .collect()
}

#[test]
fn instructions_render_from_clap_surface() {
    let rendered = render_instructions().expect("render instructions");
    let first_line = rendered.lines().next().expect("heading line");
    assert_eq!(first_line, "# verctl agent instructions");
    assert_eq!(command_names(&rendered), EXPECTED_COMMANDS);
    assert!(!rendered.contains("mise run ver"));
}

#[test]
fn skill_renders_from_clap_surface_with_package_version() {
    let rendered = render_skill().expect("render skill");
    let expected_header = indoc! {"
        ---
        name: verctl
    "};
    assert!(rendered.starts_with(expected_header));
    let version_line = rendered
        .lines()
        .find(|line| line.starts_with("version: "))
        .expect("frontmatter version line");
    assert_eq!(
        version_line,
        format!("version: {}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(command_names(&rendered), EXPECTED_COMMANDS);
    assert!(!rendered.contains("mise run ver"));
}

#[test]
fn every_served_template_renders() {
    let root = Path::new("../..").canonicalize().expect("workspace root");
    assert!(
        git::is_repository(&root),
        "templates::plan discovers sources from the git index"
    );
    let config = forge::load_config(&root.join(".config/ver.toml"))
        .unwrap_or_else(|error| panic!("load .config/ver.toml: {error:#}"));
    let versions = release::served_versions(&root, &config, &[]);
    let served = templates::plan(&root, &config.templates, &config.pins, &versions)
        .unwrap_or_else(|error| panic!("{error:#}"));
    let example = root.join(EXAMPLE_MISE);
    assert!(
        served.iter().any(|path| path == &example),
        ".config/templates/mise.toml.jinja must still serve {EXAMPLE_MISE}"
    );
}
