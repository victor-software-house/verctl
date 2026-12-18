//! Validation and path helpers for `assets.generated` entries.

use std::collections::BTreeMap;

use super::{AssetFormat, GENERATED_PLACEHOLDERS, KNOWN, is_windows_target, platform, triple};
use crate::config::Assets;

/// The first reason an `assets.generated` path is wrong, or `None`.
#[must_use]
pub fn generated_problem(assets: &Assets, bin: &str) -> Option<String> {
    if !assets.generated.is_empty()
        && !assets.targets.is_empty()
        && assets
            .targets
            .values()
            .all(|t| t.format == AssetFormat::Raw)
    {
        return Some(
            "assets.generated cannot be set when every assets target uses format: raw".to_owned(),
        );
    }
    for (at, entry) in assets.generated.iter().enumerate() {
        let rest = GENERATED_PLACEHOLDERS
            .iter()
            .fold(entry.path.clone(), |rest, placeholder| {
                rest.replace(placeholder, "")
            });
        if rest.contains(['{', '}']) {
            return Some(format!(
                "assets.generated[{at}].path {:?} has a '{{' or '}}' that is not {}",
                entry.path,
                GENERATED_PLACEHOLDERS.join(", ")
            ));
        }
    }
    for (id, spec) in &assets.targets {
        if spec.format == AssetFormat::Raw {
            continue;
        }
        let (Some((os, arch)), Some(triple)) = (platform(id, spec), triple(id, spec)) else {
            continue;
        };
        let ctx = BTreeMap::from([
            ("bin", bin.to_owned()),
            ("id", id.clone()),
            ("os", os.to_owned()),
            ("arch", arch.to_owned()),
            ("triple", triple.to_owned()),
        ]);
        let packed: Vec<String> = if assets.dir.is_some() {
            spec.files
                .as_ref()
                .unwrap_or(&assets.files)
                .iter()
                .map(|file| expand_one(&file.display().to_string(), &ctx))
                .collect()
        } else if is_windows_target(Some(os), Some(triple)) {
            vec![format!("{bin}.exe")]
        } else {
            vec![bin.to_owned()]
        };
        let cross_windows = !spec.external
            && spec.runner.is_none()
            && is_windows_target(Some(os), Some(triple))
            && KNOWN
                .iter()
                .any(|k| k.id == id && k.labels.iter().any(|l| l.starts_with("ubuntu-")));
        let mut seen: Vec<(usize, Vec<String>)> = Vec::new();
        for (at, entry) in assets.generated.iter().enumerate() {
            let expanded = expand_one(&entry.path, &ctx);
            let named = format!("assets.generated[{at}].path {:?} (target {id})", entry.path);
            if cross_windows && entry.run.iter().any(|part| part.contains("{binary}")) {
                return Some(format!(
                    "{named} runs {{binary}}, which cannot execute on a Linux cross-compile runner"
                ));
            }
            if let Some(reason) = unsafe_path(&expanded) {
                return Some(format!("{named} {reason}"));
            }
            let parts = plain_parts(&expanded);
            if parts.is_empty() {
                return Some(format!("{named} names the tarball's directory, not a file"));
            }
            if let Some((other, _)) = seen.iter().find(|(_, taken)| overlaps(taken, &parts)) {
                return Some(format!(
                    "{named} equals, contains, or sits under assets.generated[{other}].path: each names its own file"
                ));
            }
            if let Some(file) = packed.iter().find(|file| {
                let taken = plain_parts(file);
                !taken.is_empty() && overlaps(&taken, &parts)
            }) {
                return Some(format!(
                    "{named} would replace {file:?}, which the tarball already packs"
                ));
            }
            seen.push((at, parts));
        }
    }
    None
}

/// Expand `{key}` placeholders in `part` using `ctx`.
#[must_use]
pub fn expand_one(part: &str, ctx: &BTreeMap<&str, String>) -> String {
    let mut out = part.to_owned();
    for (key, value) in ctx {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

/// Why `path` could leave the tarball or name a file two ways, or `None`.
#[must_use]
pub fn unsafe_path(path: &str) -> Option<String> {
    if path.is_empty() {
        return Some("is empty".to_owned());
    }
    if path.starts_with('/') {
        return Some("is absolute: write it relative to the tarball's directory".to_owned());
    }
    if path.ends_with('/') {
        return Some("ends in /: it names a directory, not a file".to_owned());
    }
    let mut parts = path.split('/');
    if parts.clone().any(|part| part == "..") {
        return Some("has a .. component, which leaves the tarball's directory".to_owned());
    }
    if let Some(part) = parts.clone().find(|part| part.starts_with('-')) {
        return Some(format!(
            "has the component {part:?}, which starts with '-': tar would read it as an option"
        ));
    }
    parts
        .find(|part| {
            !part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
        .map(|part| {
            format!(
                "has the component {part:?}: use only ASCII letters, digits, '.', '_', and '-', so no spelling names one file two ways"
            )
        })
}

/// The components of `path` that name something: no `.`, and no empty one from
/// a repeated separator.
#[must_use]
pub fn components(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

/// [`components`] with ASCII case folded.
#[must_use]
pub fn plain_parts(path: &str) -> Vec<String> {
    components(path)
        .into_iter()
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Whether one of the two component lists equals or begins with the other.
#[must_use]
pub fn overlaps(left: &[String], right: &[String]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}
