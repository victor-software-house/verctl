//! Target resolution and `format: raw` staging helpers for release assets.

#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{
    collections::BTreeMap,
    fs::{self, DirEntry, File, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use tempfile::NamedTempFile;
use verctl_core::{
    asset_rules::{
        DeclaredTargets, KNOWN, asset_name, asset_names, components, expand_one, known_ids,
    },
    config::{AssetFormat, AssetTarget, Config},
    process, runners,
};

use super::{AssetsPlan, MatrixTarget, Pack, expand, macos_signing, strings, target_ctx};

const BINARY_PLACEHOLDER: &str = "{binary}";

/// Writes `content` to `relative`, a path of plain components, under `dir` as
/// a new regular file, making the directories on the way, and refuses a path
/// whose directory is a link, so the file cannot land outside `dir`.
pub(super) fn write_new_file(dir: &Path, relative: &str, content: &str) -> Result<()> {
    let mut at = dir.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        if parts.peek().is_none() {
            break;
        }
        match fs::symlink_metadata(&at) {
            Ok(meta) => ensure!(
                meta.is_dir(),
                "{} is a link or a file, not a directory",
                at.display()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                fs::create_dir(&at).with_context(|| format!("create {}", at.display()))?;
            }
            Err(error) => return Err(error).with_context(|| at.display().to_string()),
        }
    }
    match fs::symlink_metadata(&at) {
        Ok(meta) if meta.is_file() => {
            fs::remove_file(&at).with_context(|| format!("remove {}", at.display()))?;
        }
        Ok(_) => bail!(
            "{} is a link, a directory, or a device, not a regular file an earlier run left",
            at.display()
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| at.display().to_string()),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&at)
        .with_context(|| format!("create {}", at.display()))?;
    file.write_all(content.as_bytes())
        .with_context(|| format!("write {}", at.display()))
}

/// Reads `path`'s directory entries in deterministic sorted UTF-8 name order
/// for archive writers.
pub(super) fn sorted_dir_entries(path: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut children: Vec<_> = fs::read_dir(path)
        .with_context(|| format!("read directory {}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("list directory {}", path.display()))?;
    children.sort_by_key(DirEntry::file_name);
    children
        .into_iter()
        .map(|child| {
            let child_name = child
                .file_name()
                .into_string()
                .map_err(|raw| anyhow!("non-UTF-8 path {}", raw.display()))?;
            Ok((child_name, child.path()))
        })
        .collect()
}

/// Copies `binary` into a fresh directory under `root`, preserving `.exe` when
/// targeting Windows, and returns `(dir, entry_name)`.
pub(super) fn stage_prebuilt(
    plan: &AssetsPlan,
    id: &str,
    pack: &Pack,
    binary: &Path,
    root: &Path,
) -> Result<(PathBuf, String)> {
    anyhow::ensure!(
        matches!(pack, Pack::Binary(_)),
        "target {id:?} packs files under dir, and --prebuilt-self replaces only the one-binary pack"
    );
    anyhow::ensure!(
        binary.is_file(),
        "--prebuilt-self: {} is not a file",
        binary.display()
    );
    let dir = root.join(format!(".verctl-prebuilt-{id}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()))?;
    }
    fs::create_dir(&dir).with_context(|| format!("create {}", dir.display()))?;
    let entry = if binary
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        format!("{}.exe", plan.bin)
    } else {
        plan.bin.clone()
    };
    let staged = dir.join(&entry);
    fs::copy(binary, &staged).with_context(|| format!("stage {}", binary.display()))?;
    #[cfg(unix)]
    fs::set_permissions(&staged, Permissions::from_mode(0o755))
        .with_context(|| format!("chmod {}", staged.display()))?;
    Ok((dir, entry))
}

/// Verifies `src` and `dest` via `symlink_metadata` under the canonical
/// repository root, keeps `src` in place when both share device and inode,
/// and otherwise stages via a temporary file and atomic rename.
pub(super) fn stage_raw(root: &Path, src: &Path, dest: &Path, key: &str) -> Result<()> {
    let canonical_root =
        fs::canonicalize(root).with_context(|| format!("canonicalize {}", root.display()))?;
    let src_meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            bail!("{key}: {} is missing after the build", src.display());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("{key}: inspect {}", src.display()));
        }
    };
    if src_meta.file_type().is_symlink() {
        bail!(
            "{key}: {} is a symlink; raw targets accept only a regular file",
            src.display()
        );
    }
    anyhow::ensure!(
        src_meta.is_file(),
        "{key}: {} is not a regular file",
        src.display()
    );
    let canonical_src =
        fs::canonicalize(src).with_context(|| format!("{key}: canonicalize {}", src.display()))?;
    anyhow::ensure!(
        canonical_src.starts_with(&canonical_root),
        "{key}: {} resolves outside repository root {}",
        src.display(),
        canonical_root.display()
    );
    match fs::symlink_metadata(dest) {
        Ok(dest_meta) => {
            if dest_meta.file_type().is_symlink() {
                bail!(
                    "destination {} is a symlink; refusing to stage raw asset",
                    dest.display()
                );
            }
            anyhow::ensure!(
                dest_meta.is_file(),
                "destination {} is not a regular file; refusing to stage raw asset",
                dest.display()
            );
            let canonical_dest = fs::canonicalize(dest)
                .with_context(|| format!("canonicalize {}", dest.display()))?;
            anyhow::ensure!(
                canonical_dest.starts_with(&canonical_root),
                "destination {} resolves outside repository root {}",
                dest.display(),
                canonical_root.display()
            );
            #[cfg(unix)]
            let same_file = src_meta.dev() == dest_meta.dev() && src_meta.ino() == dest_meta.ino();
            #[cfg(not(unix))]
            let same_file = canonical_src == canonical_dest;
            if same_file {
                return Ok(());
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("inspect {}", dest.display()));
        }
    }
    let mut reader =
        File::open(&canonical_src).with_context(|| format!("{key}: open {}", src.display()))?;
    let mut temp = NamedTempFile::new_in(&canonical_root)
        .with_context(|| format!("create temp file in {}", canonical_root.display()))?;
    io::copy(&mut reader, temp.as_file_mut())
        .with_context(|| format!("copy {} to {}", src.display(), dest.display()))?;
    temp.as_file_mut()
        .flush()
        .with_context(|| format!("flush staged {}", dest.display()))?;
    let final_dest = canonical_root.join(dest.file_name().context("raw destination file name")?);
    temp.persist(&final_dest)
        .map_err(|error| error.error)
        .with_context(|| format!("stage {}", final_dest.display()))?;
    Ok(())
}

fn resolve_external_target(
    id: &str,
    spec: &AssetTarget,
    known: Option<&DeclaredTargets>,
    bin: &str,
    version: &str,
) -> Result<MatrixTarget> {
    let os = spec.os.as_deref().or_else(|| known.map(|known| known.os));
    let arch = spec
        .arch
        .as_deref()
        .or_else(|| known.map(|known| known.arch));
    let triple = spec
        .triple
        .as_deref()
        .or_else(|| known.map(|known| known.triple));
    let asset = asset_name(id, spec, bin, version, os, arch, triple).with_context(|| {
        format!(
            "external asset target {id:?} needs name, file, or os and arch for its placeholders"
        )
    })?;
    Ok(MatrixTarget {
        id: id.to_owned(),
        machine: String::new(),
        labels: Vec::new(),
        os: os.unwrap_or_default().to_owned(),
        arch: arch.unwrap_or_default().to_owned(),
        triple: triple.unwrap_or_default().to_owned(),
        asset,
    })
}

fn resolve_raw_target(
    config: &Config,
    id: &str,
    spec: &AssetTarget,
    known: Option<&DeclaredTargets>,
    bin: &str,
    version: &str,
) -> Result<(MatrixTarget, Vec<String>)> {
    let (machine, labels) = match (spec.runner.as_deref(), known) {
        (Some(runner), _) => {
            let machine = runners::one(config, "asset target", id, runner)?;
            (machine.name, machine.labels)
        }
        (None, Some(known)) => (known.labels.join(", "), strings(known.labels)),
        (None, None) => bail!(
            "raw asset target {id:?} needs runner (or set external: true, or use {})",
            known_ids()
        ),
    };
    let os = spec.os.as_deref().or_else(|| known.map(|known| known.os));
    let arch = spec
        .arch
        .as_deref()
        .or_else(|| known.map(|known| known.arch));
    let triple = spec
        .triple
        .as_deref()
        .or_else(|| known.map(|known| known.triple));
    let assets = asset_names(id, spec, bin, version, os, arch, triple).with_context(|| {
        format!("raw asset target {id:?} references a placeholder whose platform field is unset")
    })?;
    let asset = assets
        .first()
        .cloned()
        .with_context(|| format!("raw asset target {id:?} resolved no output file names"))?;
    Ok((
        MatrixTarget {
            id: id.to_owned(),
            machine,
            labels,
            os: os.unwrap_or_default().to_owned(),
            arch: arch.unwrap_or_default().to_owned(),
            triple: triple.unwrap_or_default().to_owned(),
            asset,
        },
        assets,
    ))
}

pub(super) fn resolve_target(
    config: &Config,
    id: &str,
    spec: &AssetTarget,
    bin: &str,
    version: &str,
) -> Result<(MatrixTarget, Vec<String>)> {
    let known = KNOWN.iter().find(|known| known.id == id);
    match (spec.external, spec.format == AssetFormat::Raw) {
        (true, _) => {
            let target = resolve_external_target(id, spec, known, bin, version)?;
            let asset = target.asset.clone();
            Ok((target, vec![asset]))
        }
        (false, true) => resolve_raw_target(config, id, spec, known, bin, version),
        (false, false) => {
            let (machine, labels, os, arch, triple) = if let Some(known) = known {
                let (machine, labels) = match spec.runner.as_deref() {
                    Some(runner) => {
                        let machine = runners::one(config, "asset target", id, runner)?;
                        (machine.name, machine.labels)
                    }
                    None => (known.labels.join(", "), strings(known.labels)),
                };
                (
                    machine,
                    labels,
                    spec.os.as_deref().unwrap_or(known.os),
                    spec.arch.as_deref().unwrap_or(known.arch),
                    spec.triple.as_deref().unwrap_or(known.triple),
                )
            } else {
                let (Some(runner), Some(os), Some(arch), Some(triple)) = (
                    spec.runner.as_deref(),
                    spec.os.as_deref(),
                    spec.arch.as_deref(),
                    spec.triple.as_deref(),
                ) else {
                    bail!(
                        "unknown asset target {id:?} needs runner, os, arch, triple (or use {})",
                        known_ids()
                    );
                };
                let machine = runners::one(config, "asset target", id, runner)?;
                (machine.name, machine.labels, os, arch, triple)
            };
            let asset = asset_name(id, spec, bin, version, Some(os), Some(arch), Some(triple))
                .with_context(|| {
                    format!("asset target {id:?} cannot resolve an asset file name")
                })?;
            let assets = vec![asset.clone()];
            Ok((
                MatrixTarget {
                    id: id.to_owned(),
                    machine,
                    labels,
                    os: os.to_owned(),
                    arch: arch.to_owned(),
                    triple: triple.to_owned(),
                    asset,
                },
                assets,
            ))
        }
    }
}

/// Runs the target's `prepare` and `build` commands.
pub(super) fn run_recipe(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    root: &Path,
    ctx: &BTreeMap<&str, String>,
) -> Result<()> {
    let recipe = plan
        .recipes
        .get(&target.id)
        .with_context(|| format!("target {:?} is not in assets", target.id))?;
    let timeout = plan.step_limit_of(&target.id);
    let mut ctx = ctx.clone();
    let info_plist = match plan.macos.info_plists.get(&target.id) {
        Some(rel) => {
            let full = root.join(rel);
            anyhow::ensure!(
                full.is_file(),
                "assets.{}.info_plist: {} is not a file",
                target.id,
                full.display()
            );
            let abs = fs::canonicalize(&full)
                .with_context(|| format!("canonicalize {}", full.display()))?;
            let text = abs
                .to_str()
                .with_context(|| format!("info_plist path {} is not valid UTF-8", abs.display()))?
                .to_owned();
            ctx.insert("info_plist", text);
            Some(abs)
        }
        None => None,
    };
    if !recipe.prepare.is_empty() {
        let prepare = expand(&recipe.prepare, &ctx);
        process::run_inherit(&prepare, timeout).context("assets.prepare")?;
    }
    if let Some(abs_plist) = info_plist.as_deref().filter(|_| !recipe.custom_build) {
        if matches!(
            plan.packs.get(&target.id),
            Some(Pack::Files {
                dir: _,
                files: _,
                list: _,
            })
        ) {
            let stock = expand(&recipe.build, &ctx);
            process::run_inherit(&stock, timeout).context("assets.build")?;
        }
        let build = macos_signing::cargo_rustc_info_plist_argv(
            &plan.package,
            &target.triple,
            &plan.bin,
            abs_plist,
        )?;
        process::run_inherit(&build, timeout).context("assets.build")?;
    } else {
        let build = expand(&recipe.build, &ctx);
        process::run_inherit(&build, timeout).context("assets.build")?;
    }
    Ok(())
}

/// Writes each `generated` file under `dir` from the output of its command,
/// and returns `files` with their paths added, so the archive packs them
/// beside what the build made. `{binary}` is `binary`.
pub(super) fn generate(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    dir: &Path,
    binary: &Path,
    mut files: Vec<String>,
) -> Result<Vec<String>> {
    let mut ctx = target_ctx(plan, target);
    ctx.insert("binary", binary.to_str().context("binary path")?.to_owned());
    for entry in &plan.generated {
        let relative = components(&expand_one(&entry.path, &ctx)).join("/");
        if entry
            .run
            .iter()
            .any(|part| part.contains(BINARY_PLACEHOLDER))
        {
            anyhow::ensure!(
                binary.is_file(),
                "assets.generated {relative}: {} is not a file, and its `run` uses it as {{binary}}",
                binary.display()
            );
        }
        let content = process::run_limited(
            &expand(&entry.run, &ctx),
            &[],
            plan.step_limit_of(&target.id),
        )
        .with_context(|| format!("assets.generated {relative}"))?;
        write_new_file(dir, &relative, &content)
            .with_context(|| format!("assets.generated {relative}"))?;
        files.push(relative);
    }
    Ok(files)
}
