//! Compile-time Askama templates for `ver instructions` and `ver skill`.

use anyhow::{Context, Result};
use askama::Template;
use clap::CommandFactory;
use ctl_core::catalog::CommandCatalog;
use ctl_core::format::Formats;

use crate::cli::Cli;

#[derive(Template)]
#[template(path = "instructions.md.jinja", escape = "none")]
struct InstructionsTemplate<'a> {
    catalog: &'a CommandCatalog,
}

#[derive(Template)]
#[template(path = "SKILL.md.jinja", escape = "none")]
struct SkillTemplate<'a> {
    catalog: &'a CommandCatalog,
    version: &'a str,
}

fn catalog() -> CommandCatalog {
    CommandCatalog::from_command("ver", &Formats::builtin().augment(Cli::command()))
}

/// Render the installed-version operator contract printed by `ver
/// instructions`.
///
/// # Errors
///
/// Returns an error when the compiled template fails to format.
pub fn render_instructions() -> Result<String> {
    let catalog = catalog();
    let mut rendered = InstructionsTemplate { catalog: &catalog }
        .render()
        .context("render instructions")?;
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered)
}

/// Render the installed-version Agent Skill (`SKILL.md`) printed by `ver
/// skill`.
///
/// # Errors
///
/// Returns an error when the compiled template fails to format.
pub fn render_skill() -> Result<String> {
    let catalog = catalog();
    let mut rendered = SkillTemplate {
        catalog: &catalog,
        version: env!("CARGO_PKG_VERSION"),
    }
    .render()
    .context("render skill")?;
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered)
}

#[cfg(test)]
mod tests;
