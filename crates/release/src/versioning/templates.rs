//! Render the files a repo serves, from templates that say what they are for.
//!
//! Every template lives flat in `.config/templates/` and **declares where it
//! goes** in Jinja's own syntax. It needs no manifest beside it and no mirrored
//! directory tree:
//!
//! ```jinja
//! {%- set path = "tasks/q" -%}
//! {%- set executable = true -%}
//! #!/usr/bin/env bash
//! #MISE tools = { "packslip:victor-software-house/qctl" = "{{ versions["qctl"] }}" }
//! ```
//!
//! Jinja has no frontmatter, but a top-level `{% set %}` is its equivalent.
//! It is an export, readable from the evaluated state, so the metadata
//! travels inside the file it describes. `q.jinja` above serves `tasks/q/q`.
//! The file name defaults to the template's own. Most templates therefore
//! declare one line, and nothing accumulates in configuration.
//!
//! `Declared` is the whole schema, parsed once and resolved into a checked
//! `Served`. Trim declarations with `{%- … -%}`: a shebang has to stay on line
//! one.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use ctl_core::Surface;
use ctl_core::surface::add_fragments;
use ctl_core::validate::{cannot_be_empty, inside_the_repo, one_file_name};
use garde::Validate;
use minijinja::value::Value;
use minijinja::{Environment, State, UndefinedBehavior, context};
use serde::Deserialize;
use verctl_core::config::{Pin, Templates};
use verctl_core::pins;
use verctl_git as git;

/// The owner name this CLI renders in the shared `.config/templates/` tree.
const OWNER: &str = "verctl";

/// What a template declares about the file it serves. The declarations are
/// top-level `{%- set … -%}` exports in Jinja's own syntax, read as one schema
/// and checked at the boundary. Other exports are the template's own business.
/// A name it uses to build a line is not a declaration.
#[derive(Debug, Deserialize, Validate)]
#[garde(allow_unvalidated)]
struct Declared {
    /// The directory the target goes in. When omitted, the repository root.
    #[serde(default)]
    #[garde(custom(inside_the_repo))]
    path: PathBuf,
    /// The target file's name. When undeclared, it is this template's own name
    /// without the suffix, which a served file almost always wants. The
    /// fallback is seeded before parsing, so this is never absent.
    #[garde(custom(one_file_name))]
    name: String,
    /// Whether the target is executable.
    ///
    /// Git records one bit of mode for a
    /// regular file and nothing else ("only 0755 and 0644 are valid for
    /// regular files", gitformat-index). Its other modes are not files a
    /// template renders: 120000 is a symlink, 160000 a gitlink, 040000 a tree.
    /// So there is no third state, and no mode field: when omitted, the file is
    /// 0644.
    #[serde(default)]
    executable: bool,
    /// Which CLI renders this template in the shared `.config/templates/`
    /// directory. When omitted, `"verctl"`. A template declaring another owner
    /// (such as `"qctl"`) is skipped by `verctl`.
    #[serde(default = "Declared::default_owner")]
    #[garde(custom(cannot_be_empty(
        "omit owner for verctl, or name the CLI that owns this template"
    )))]
    owner: String,
}

/// Render every served template and return the files written.
///
/// # Errors
///
/// Returns an error when:
///
/// - the tracked files cannot be listed;
/// - a template exists in the source tree but is neither tracked nor ignored;
/// - a template cannot be read, parsed, or rendered;
/// - a template's declarations do not match the schema;
/// - a template's target escapes the repository or is a symlink;
/// - a target cannot be written.
pub fn write(
    root: &Path,
    config: &Templates,
    pins: &[Pin],
    versions: &[(String, String)],
    surface: Option<&Surface>,
) -> Result<Vec<PathBuf>> {
    let rendered = render(root, config, pins, versions, surface)?;
    for served in &rendered {
        let path = root.join(&served.target);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        fs::write(&path, &served.body)
            .with_context(|| format!("write {}", served.target.display()))?;
        let mode = if served.executable { 0o755 } else { 0o644 };
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .with_context(|| format!("chmod {}", served.target.display()))?;
    }
    Ok(rendered
        .into_iter()
        .map(|served| root.join(served.target))
        .collect())
}

/// Whether this repo serves anything from a template at all.
///
/// A repo that serves nothing must not pay for what rendering needs. That cost
/// is reading every package's manifest to build the version map, so the caller
/// checks first.
///
/// # Errors
///
/// Returns an error when the tracked files cannot be listed, or when a
/// template exists in the source tree but is neither tracked nor ignored.
pub fn any(root: &Path, config: &Templates) -> Result<bool> {
    Ok(!sources(root, config)?.is_empty())
}

/// Same checks as `write`, without touching disk.
///
/// # Errors
///
/// Returns an error under the conditions of [`write()`], except that no target
/// is written, so a write failure cannot occur.
pub fn plan(
    root: &Path,
    config: &Templates,
    pins: &[Pin],
    versions: &[(String, String)],
    surface: Option<&Surface>,
) -> Result<Vec<PathBuf>> {
    Ok(render(root, config, pins, versions, surface)?
        .into_iter()
        .map(|served| root.join(served.target))
        .collect())
}

/// A served file whose bytes differ from what its template renders.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Drift {
    /// The served file, relative to the repository root.
    pub target: PathBuf,
    /// The template that renders it.
    pub template: PathBuf,
}

/// Every served file that differs from its rendering at `versions`, missing
/// files included, so one run lists every file to fix.
///
/// # Errors
///
/// Returns an error under the conditions of [`plan()`], or when a target
/// exists and cannot be read.
pub fn drift(
    root: &Path,
    config: &Templates,
    pins: &[Pin],
    versions: &[(String, String)],
    surface: Option<&Surface>,
) -> Result<Vec<Drift>> {
    let mut drifted = Vec::new();
    for served in render(root, config, pins, versions, surface)? {
        let path = root.join(&served.target);
        let matches = match fs::read(&path) {
            Ok(bytes) => bytes == served.body.as_bytes(),
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", served.target.display()));
            }
        };
        if !matches {
            drifted.push(Drift {
                target: served.target,
                template: served.template,
            });
        }
    }
    Ok(drifted)
}

/// One template's output, buffered in memory until every template has rendered
/// and no target is claimed twice.
struct Served {
    template: PathBuf,
    target: PathBuf,
    body: String,
    executable: bool,
}

/// Render every template in memory. Nothing is written here, so a template
/// that fails, or a target a `pins` entry also rewrites, stops the run before
/// any file changes.
fn render(
    root: &Path,
    config: &Templates,
    pins: &[Pin],
    versions: &[(String, String)],
    surface: Option<&Surface>,
) -> Result<Vec<Served>> {
    let versions_map: BTreeMap<_, _> = versions
        .iter()
        .map(|(name, version)| (name.clone(), version.clone()))
        .collect();
    let context = surface.map_or_else(
        || {
            context! {
                versions => versions_map,
            }
        },
        |verctl_surface| {
            context! {
                versions => versions_map,
                verctl_surface,
            }
        },
    );
    let mut environment = Environment::new();
    environment.set_undefined_behavior(UndefinedBehavior::Strict);
    environment.set_keep_trailing_newline(true);
    add_fragments(&mut environment).context("register ctl-core operator fragments")?;

    let mut rendered = Vec::new();
    for template in sources(root, config)? {
        let source = fs::read_to_string(root.join(&template))
            .with_context(|| format!("read template {}", template.display()))?;
        let name = template.display().to_string();
        let compiled = environment
            .template_from_named_str(&name, &source)
            .with_context(|| format!("parse template {name}"))?;
        let captured = match compiled.render_captured(&context) {
            Ok(captured) => captured,
            Err(_) if is_foreign_template(&name, &source) => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("render template {}", template.display()));
            }
        };
        let body = captured.output().to_owned();
        if has_foreign_owner(captured.state()) {
            continue;
        }
        let declared = Declared::parse(&template, config, captured.state())?;
        if declared.owner != OWNER {
            continue;
        }
        let target = declared.target();
        ensure_inside(root, &target).with_context(|| format!("template {}", template.display()))?;
        refuse_pinned(&template, &target, pins)?;
        refuse_duplicate_target(&template, &target, &rendered)?;
        rendered.push(Served {
            template,
            target,
            body,
            executable: declared.executable,
        });
    }
    Ok(rendered)
}

/// Whether `source` declares an `owner` other than [`OWNER`] when rendered
/// leniently. A template owned by another CLI can reference context variables
/// `verctl` does not provide, so a strict render fails before `Declared::parse`
/// runs; this probe lets `verctl` skip it without masking errors in its own
/// templates.
fn is_foreign_template(name: &str, source: &str) -> bool {
    let mut probe = Environment::new();
    probe.set_undefined_behavior(UndefinedBehavior::Chainable);
    probe.set_keep_trailing_newline(true);
    if add_fragments(&mut probe).is_err() {
        return false;
    }
    let Ok(compiled) = probe.template_from_named_str(name, source) else {
        return false;
    };
    let Ok(captured) = compiled.render_captured(context! {}) else {
        return false;
    };
    has_foreign_owner(captured.state())
}

/// Whether an evaluated template state declares a non-empty string `owner`
/// other than [`OWNER`]. Checking this before [`Declared::parse`] lets
/// foreign templates carry their own export schema without failing verctl.
fn has_foreign_owner(state: &State<'_, '_>) -> bool {
    let Some(owner) = state.lookup("owner") else {
        return false;
    };
    owner
        .as_str()
        .is_some_and(|value| !value.trim().is_empty() && value != OWNER)
}

/// A served file has one template. Two templates resolving to the same target
/// would let whichever runs last silently overwrite the other.
fn refuse_duplicate_target(template: &Path, target: &Path, earlier: &[Served]) -> Result<()> {
    if let Some(first) = earlier
        .iter()
        .find(|served| without_cur_dir(&served.target).eq(without_cur_dir(target)))
    {
        bail!(
            "{target} has two owners: templates {first} and {second} both render it; keep one",
            target = target.display(),
            first = first.template.display(),
            second = template.display(),
        );
    }
    Ok(())
}

/// A served file has one owner. `version` rewrites pins before it renders
/// templates. A template would then overwrite a pin's edit without a word. The
/// target is known only once its template has rendered.
fn refuse_pinned(template: &Path, target: &Path, pins: &[Pin]) -> Result<()> {
    if let Some(pin) = pins
        .iter()
        .find(|pin| without_cur_dir(&pin.file).eq(without_cur_dir(target)))
    {
        bail!(
            "{target} has two owners: template {template} renders it, and the pins entry for {file} (package {package}) rewrites it; keep one",
            target = target.display(),
            template = template.display(),
            file = pin.file.display(),
            package = pin.package,
        );
    }
    Ok(())
}

/// A path's parts without `.`. `Path::components()` keeps a leading `.`, so
/// `./tools.toml` and `tools.toml` would compare unequal while naming one file.
/// Both paths are already refused when they climb with `..`, and either file
/// may not exist yet, so dropping `.` is all the comparison needs.
fn without_cur_dir(path: &Path) -> impl Iterator<Item = Component<'_>> {
    path.components()
        .filter(|part| !matches!(part, Component::CurDir))
}

impl Declared {
    fn default_owner() -> String {
        OWNER.to_owned()
    }

    /// Read the whole schema at once from an evaluated template, with `name`
    /// seeded. Types and shapes belong to the schema: `path = 5` and
    /// `name = "a/b"` fail here instead of at write time.
    fn parse(template: &Path, config: &Templates, state: &State<'_, '_>) -> Result<Self> {
        let mut exports: BTreeMap<&str, Value> = state
            .exports()
            .into_iter()
            .filter_map(|name| state.lookup(name).map(|value| (name, value)))
            .filter(|(_, value)| !value.is_undefined() && !value.is_none())
            .collect();
        let own_name = template
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(&config.suffix))
            .with_context(|| {
                format!(
                    "{}: template name does not end in {}",
                    template.display(),
                    config.suffix
                )
            })?;
        exports
            .entry("name")
            .or_insert_with(|| Value::from(own_name));
        let declared = Self::deserialize(Value::from_serialize(&exports))
            .with_context(|| format!("{}: declarations", template.display()))?;
        declared
            .validate()
            .with_context(|| format!("{}: declarations", template.display()))?;
        Ok(declared)
    }

    /// Where the output goes.
    fn target(&self) -> PathBuf {
        self.path.join(&self.name)
    }
}

/// Every tracked template in the source tree. Flat or nested, the layout does
/// not matter: each template declares its own target.
///
/// Only tracked templates count, because `version` stages what it renders. A
/// template git does not carry would put a served file on the tag with no
/// source beside it. `check` would also have nothing to compare against on a
/// fresh clone.
///
/// A template that is present and untracked stops the run instead of rendering
/// nothing. Without that stop, adding a served file would give silence and
/// serve the stale file.
fn sources(root: &Path, config: &Templates) -> Result<Vec<PathBuf>> {
    let tracked: Vec<PathBuf> = git::tracked(root)?
        .into_iter()
        .filter(|path| is_template(path, config))
        .collect();
    if git::is_repository(root) {
        refuse_untracked(root, config, &tracked)?;
    }
    Ok(tracked)
}

fn is_template(path: &Path, config: &Templates) -> bool {
    path.starts_with(&config.source)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(&config.suffix))
}

/// A template present in the source tree that the repo neither tracks nor
/// ignores was written and forgotten. One it ignores was written and disowned,
/// which is a repo saying it is not part of what it publishes. That is the same
/// thing `git::tracked` reads the index for, so that one is left alone.
fn refuse_untracked(root: &Path, config: &Templates, tracked: &[PathBuf]) -> Result<()> {
    let loose: Vec<String> = present(&root.join(&config.source), &config.suffix)?
        .iter()
        .filter_map(|path| path.strip_prefix(root).ok())
        .filter(|path| !tracked.iter().any(|known| known == path))
        .filter(|path| !git::is_ignored(root, path))
        .map(|path| path.display().to_string())
        .collect();
    if loose.is_empty() {
        return Ok(());
    }
    bail!(
        "a template git does not track renders nothing: {} — commit it or delete it",
        loose.join(", ")
    );
}

/// Every template in `dir` and its subdirectories. A directory that is not
/// there contains none: a repo serving nothing writes no source tree.
///
/// Symlinks are skipped instead of followed. One pointing at an ancestor could
/// otherwise recurse forever, and one pointing outside could pull a foreign
/// file into this repo's answer. `ensure_inside` refuses a symlinked target for
/// the same reason.
fn present(dir: &Path, suffix: &str) -> Result<Vec<PathBuf>> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.with_context(|| dir.display().to_string())?.path();
        let kind = fs::symlink_metadata(&path)
            .with_context(|| path.display().to_string())?
            .file_type();
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            found.extend(present(&path, suffix)?);
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(suffix))
        {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// A target a template may write: inside the repository, not through a
/// symlink, and not escaping upward.
fn ensure_inside(root: &Path, target: &Path) -> Result<()> {
    pins::ensure_inside_repo(root, target, "target")
}

#[cfg(test)]
mod tests;
