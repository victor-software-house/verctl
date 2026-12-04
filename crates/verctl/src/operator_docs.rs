//! Operator files kept in the repository. Clap and the consumer's prose build
//! them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

use ctl_core::surface;
use minijinja::{Value, context};

use crate::{cli, forge, git, release, templates};

const SKILL_TEMPLATE: &str = ".config/templates/SKILL.md.jinja";
const INSTRUCTIONS_TEMPLATE: &str = ".config/operator/instructions.md.jinja";
const SKILL: &str = "skills/verctl/SKILL.md";
const INSTRUCTIONS: &str = "crates/verctl/src/instructions.md";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn repo_file(relative: &str) -> String {
    fs::read_to_string(workspace_root().join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

fn render_template(relative: &str, context: &Value) -> String {
    let source = repo_file(relative);
    let environment =
        surface::environment().unwrap_or_else(|error| panic!("operator environment: {error}"));
    environment
        .template_from_named_str(relative, &source)
        .unwrap_or_else(|error| panic!("parse {relative}: {error}"))
        .render(context)
        .unwrap_or_else(|error| panic!("render {relative}: {error}"))
}

fn assert_committed(relative: &str, rendered: &str) {
    let path = workspace_root().join(relative);
    if env::var_os("UPDATE_OPERATOR_DOCS").is_some() {
        fs::write(&path, rendered)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }
    assert_eq!(rendered, repo_file(relative));
}

fn surface() -> ctl_core::Surface {
    cli::operator_surface()
}

#[test]
fn skill_is_the_committed_surface_render() {
    let versions = BTreeMap::from([("verctl".to_owned(), env!("CARGO_PKG_VERSION").to_owned())]);
    let rendered = render_template(
        SKILL_TEMPLATE,
        &context! {
            verctl_surface => surface(),
            versions,
        },
    );
    assert_committed(SKILL, &rendered);
}

#[test]
fn instructions_are_the_committed_surface_render() {
    let rendered = render_template(
        INSTRUCTIONS_TEMPLATE,
        &context! {
            surface => surface(),
        },
    );
    assert_committed(INSTRUCTIONS, &rendered);
}

#[test]
fn every_served_template_renders() {
    let root = workspace_root();
    assert!(
        git::is_repository(&root),
        "templates::plan discovers sources from the git index"
    );
    let config = forge::load_config(&root.join(".config/ver.toml"))
        .unwrap_or_else(|error| panic!("load .config/ver.toml: {error:#}"));
    let versions = release::served_versions(&root, &config, &[]);
    let served = templates::plan(
        &root,
        &config.templates,
        &config.pins,
        &versions,
        Some(&surface()),
    )
    .unwrap_or_else(|error| panic!("{error:#}"));
    let skill = root.join(SKILL);
    assert!(
        served.iter().any(|path| path == &skill),
        "{SKILL_TEMPLATE} must still serve {SKILL}"
    );
}
