//! Compile-time Askama templates for `ver instructions` and `ver skill`.

use anyhow::{Context, Result};
use askama::Template;
use clap::CommandFactory;
use ctl_core::Surface;
use ctl_core::format::Formats;

use crate::cli::Cli;

#[derive(Template)]
#[template(path = "instructions.md.jinja", escape = "none")]
struct InstructionsTemplate<'a> {
    surface: &'a Surface,
}

#[derive(Template)]
#[template(path = "SKILL.md.jinja", escape = "none")]
struct SkillTemplate<'a> {
    surface: &'a Surface,
    version: &'a str,
}

fn surface() -> Surface {
    Surface::from_command(Formats::builtin().augment(Cli::command()), "ver")
}

/// Render the installed-version operator contract printed by `ver
/// instructions`.
///
/// # Errors
///
/// Returns an error when the compiled template fails to format.
pub fn render_instructions() -> Result<String> {
    let surface = surface();
    let mut rendered = InstructionsTemplate { surface: &surface }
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
    let surface = surface();
    let mut rendered = SkillTemplate {
        surface: &surface,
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
