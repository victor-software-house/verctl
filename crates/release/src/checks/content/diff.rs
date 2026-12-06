use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, io, process, str};

use anyhow::{Context, Result};
use serde_json::Value;
use toml_edit::{DocumentMut, Item};
use verctl_core::detect;
use verctl_core::lockfile::{self, Change, Format, Kind, Lockfile};
use verctl_git::{self as git, MergeBase};

use super::{FileDelta, KEYS_NAMED};

/// Every lockfile change no planned workspace version explains.
pub(super) fn lock_changes(
    base: &MergeBase,
    moved: &[FileDelta],
    locks: &[(&str, Kind)],
) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    for &(path, kind) in locks {
        let format = match kind {
            Kind::Parsed(format) => format,
            Kind::Unchanged => {
                problems.push(format!(
                    "{path}: records no workspace version, so the version step leaves it unchanged"
                ));
                continue;
            }
            Kind::Unreadable => {
                problems.push(format!(
                    "{path}: verctl does not read this lockfile, so a Version PR may not change it"
                ));
                continue;
            }
        };
        let (Some(before), Some(after)) = (base.base_bytes(path)?, base.worktree_bytes(path)?)
        else {
            problems.push(format!(
                "{path}: the version step neither adds nor deletes a lockfile"
            ));
            continue;
        };
        let (before, after) = match (parse(format, &before), parse(format, &after)) {
            (Ok(before), Ok(after)) => (before, after),
            (Err(error), _) | (_, Err(error)) => {
                problems.push(format!("{path}: {error:#}"));
                continue;
            }
        };
        let lock_dir = Path::new(path).parent().unwrap_or_else(|| Path::new(""));
        for change in before.compare(&after) {
            if !explained(&change, format, lock_dir, moved) {
                problems.push(format!("{path}: {change}"));
            }
        }
    }
    Ok(problems)
}

fn explained(change: &Change, format: Format, lock_dir: &Path, moved: &[FileDelta]) -> bool {
    let Change::Member {
        label,
        name,
        from,
        to,
    } = change
    else {
        return false;
    };
    moved.iter().any(|bump| {
        from.as_deref() == Some(bump.from.as_str())
            && to.as_deref() == Some(bump.to.as_str())
            && bump.member.records(format, lock_dir, name, label)
    })
}

/// Each lockfile that records a moved workspace version at another version:
/// its owner did not run after the bump.
pub(super) fn stale_locks(base: &MergeBase, moved: &[FileDelta]) -> Result<Vec<String>> {
    let workdir = base.workdir();
    let mut problems = Vec::new();
    let mut parsed: BTreeMap<String, Option<(Format, Lockfile)>> = BTreeMap::new();
    for bump in moved {
        let manifest = workdir.join(bump.member.manifest());
        let mut locks = Vec::new();
        if let Some(lock) = detect::owner(&manifest).and_then(|owner| owner.lockfile) {
            locks.push(lock);
        }
        locks.extend(
            detect::excluded_cargo_owners(&manifest, bump.member.names())
                .into_iter()
                .filter_map(|owner| owner.lockfile),
        );
        let mut checked_rels = BTreeSet::new();
        for lock in locks {
            let rel = relative(&lock, workdir)?;
            if !checked_rels.insert(rel.clone()) {
                continue;
            }
            if let Entry::Vacant(slot) = parsed.entry(rel.clone()) {
                let read = match lockfile::kind(&lock) {
                    Some(Kind::Parsed(format)) => git::read_optional(&lock)?
                        .and_then(|bytes| parse(format, &bytes).ok())
                        .map(|lockfile| (format, lockfile)),
                    _ => None,
                };
                slot.insert(read);
            }
            let Some(Some((format, lockfile))) = parsed.get(&rel) else {
                continue;
            };
            let lock_dir = Path::new(&rel).parent().unwrap_or_else(|| Path::new(""));
            for entry in lockfile.members() {
                if !bump
                    .member
                    .records(*format, lock_dir, &entry.name, &entry.label)
                    || !entry.follows_version(*format)
                {
                    continue;
                }
                if entry.version.as_deref() != Some(bump.to.as_str()) {
                    problems.push(format!(
                        "{rel}: records `{}` at {}, and the version step moves it to {}",
                        entry.label,
                        entry.version.as_deref().unwrap_or("no version"),
                        bump.to
                    ));
                }
            }
        }
    }
    Ok(problems)
}

fn parse(format: Format, bytes: &[u8]) -> Result<Lockfile> {
    let text = str::from_utf8(bytes).context("not UTF-8")?;
    Lockfile::parse(format, text)
}

/// One line naming how a file the version step writes differs from the
/// replay. It lists the keys of a TOML or JSON manifest, or the first
/// differing line.
pub(super) fn describe(path: &str, expected: Option<&[u8]>, actual: Option<&[u8]>) -> String {
    match (expected, actual) {
        (Some(_), None) => format!("{path}: the version step writes this file, and it is missing"),
        (None, Some(_)) => format!("{path}: the version step removes this file"),
        (Some(expected), Some(actual)) => {
            let at = differences(path, expected, actual);
            if at.is_empty() {
                format!("{path}: differs from what the version step writes")
            } else {
                format!(
                    "{path}: differs from what the version step writes at {}",
                    at.join(", ")
                )
            }
        }
        (None, None) => format!("{path}: differs from what the version step writes"),
    }
}

/// The keys of a TOML or JSON file whose values differ, or the first line
/// that differs in any other text.
fn differences(path: &str, expected: &[u8], actual: &[u8]) -> Vec<String> {
    let (Ok(expected), Ok(actual)) = (str::from_utf8(expected), str::from_utf8(actual)) else {
        return Vec::new();
    };
    let extension = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let flat = |text: &str| -> Option<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        match extension.as_deref() {
            Some("toml") => {
                let document = text.parse::<DocumentMut>().ok()?;
                flatten_toml("", document.as_item(), &mut out);
            }
            Some("json") => {
                flatten_json("", &serde_json::from_str::<Value>(text).ok()?, &mut out);
            }
            _ => return None,
        }
        Some(out)
    };
    if let (Some(expected), Some(actual)) = (flat(expected), flat(actual)) {
        let keys: BTreeSet<&String> = expected.keys().chain(actual.keys()).collect();
        return keys
            .into_iter()
            .filter(|key| expected.get(*key) != actual.get(*key))
            .take(KEYS_NAMED)
            .map(|key| format!("`{key}`"))
            .collect();
    }
    let mut expected_lines = expected.lines();
    let mut actual_lines = actual.lines();
    let mut number = 1;
    loop {
        match (expected_lines.next(), actual_lines.next()) {
            (None, None) => return Vec::new(),
            (left, right) if left == right => number += 1,
            _ => return vec![format!("line {number}")],
        }
    }
}

fn join_key(prefix: &str, key: &str) -> String {
    if prefix.is_empty() { key.to_owned() } else { format!("{prefix}.{key}") }
}

fn flatten_toml(prefix: &str, item: &Item, out: &mut BTreeMap<String, String>) {
    if let Some(table) = item.as_table_like() {
        for (key, value) in table.iter() {
            flatten_toml(&join_key(prefix, key), value, out);
        }
    } else if let Some(array) = item.as_array_of_tables() {
        for (index, table) in array.iter().enumerate() {
            for (key, value) in table {
                flatten_toml(
                    &join_key(&join_key(prefix, &index.to_string()), key),
                    value,
                    out,
                );
            }
        }
    } else if let Some(value) = item.as_value() {
        out.insert(prefix.to_owned(), value.to_string().trim().to_owned());
    }
}

fn flatten_json(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                flatten_json(&join_key(prefix, key), value, out);
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                flatten_json(&join_key(prefix, &index.to_string()), value, out);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.insert(prefix.to_owned(), value.to_string());
        }
    }
}

/// `path` relative to `base`, with `/` separators and no `.` components.
pub(crate) fn relative(path: &Path, base: &Path) -> Result<String> {
    let rel = path
        .strip_prefix(base)
        .with_context(|| format!("{} is outside {}", path.display(), base.display()))?;
    let parts: Vec<String> = rel
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    Ok(parts.join("/"))
}

/// A command-line path inside the working tree, relative to it. A path that
/// does not exist yet, such as an empty fragment directory, is placed through
/// its parent.
pub(crate) fn inside(workdir: &Path, path: &Path) -> Result<PathBuf> {
    let absolute = if let Ok(absolute) = path.canonicalize() {
        absolute
    } else {
        let name = path.file_name().context("a path with no file name")?;
        let parent = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        parent
            .canonicalize()
            .with_context(|| parent.display().to_string())?
            .join(name)
    };
    Ok(PathBuf::from(relative(&absolute, workdir)?))
}

/// A directory under the system temporary directory, removed on drop.
pub(crate) struct Scratch(PathBuf);

/// The number the next [`Scratch`] of this process tries first.
static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

/// How many names [`Scratch::new`] tries before it fails, so a run of
/// names another user created in the shared temporary directory makes it
/// fail instead of retrying forever.
const SCRATCH_ATTEMPTS: u32 = 1000;

impl Scratch {
    /// Each directory takes the process id and a number no other `Scratch`
    /// of this process took, so two made in the same instant never share a
    /// name. A name a dead process with the same id left behind is skipped,
    /// within [`SCRATCH_ATTEMPTS`] tries.
    pub(crate) fn new() -> Result<Self> {
        let mut attempts = 0;
        let dir = loop {
            attempts += 1;
            let number = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!("verctl-version-pr-{}-{number}", process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && attempts < SCRATCH_ATTEMPTS => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("create {}", dir.display()));
                }
            }
        };
        match dir.canonicalize() {
            Ok(canonical) => Ok(Self(canonical)),
            Err(error) => {
                let _ = fs::remove_dir_all(&dir);
                Err(error).with_context(|| dir.display().to_string())
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
