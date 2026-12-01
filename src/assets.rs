//! Native release assets. Only the targets listed under `assets`.
//!
//! Each named entry is one target: the platform it produces and the single
//! machine that builds it. One platform is one tarball is one machine. So
//! `runner` names one machine from `runners` and is not a list. Two machines
//! under one target would overwrite each other's tarball.
//!
//! Omit `assets` when there is no host binary. Override `prepare`, `build`,
//! and `binary` when the stock rust recipe is the wrong stack, and set `dir`
//! and `files` when a tarball contains more than the binary. A target that
//! ships other files lists its own `files`. PR CI never reads this list.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::config::{AssetTarget, Assets, Attest, Config, Generated};
use crate::{git, github, process, release, runners};

/// Time limit for each build step of one target.
pub const BUILD_TIMEOUT: Duration = Duration::from_mins(15);

/// The signed packslip a Release carries when `.ctl/ver.yaml` sets `packslip`:
/// the file name `packslip` writes for a project at the root of its repository.
pub const BUNDLE: &str = "packslip.sigstore.json";

/// The Rust target triple this verctl was compiled for, which `build.rs`
/// reads from Cargo's `TARGET`. `release asset --prebuilt-self` packs the
/// running verctl only for a target of this triple.
pub const BUILD_TARGET: &str = env!("BUILD_TARGET");

/// The tarball name of a target that sets no `tarball`.
const DEFAULT_TARBALL: &str = "{bin}_{version}_{os}_{arch}.tar.gz";

/// One row of a GitHub Actions `strategy.matrix`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatrixTarget {
    /// The target's name under `assets`, such as `linux-x64`.
    pub id: String,
    /// The machine as declared, for the grid. `runs-on:` gets `labels`.
    pub machine: String,
    /// The `runs-on:` labels of the machine that builds this target.
    pub labels: Vec<String>,
    /// Operating system the binary runs on.
    pub os: String,
    /// CPU architecture the binary runs on.
    pub arch: String,
    /// Rust target triple passed to the build.
    pub triple: String,
    /// File name of the release tarball.
    pub asset: String,
}

/// The `strategy.matrix` of the build job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Matrix {
    /// One entry per target.
    pub include: Vec<MatrixTarget>,
}

/// What the asset legs build, and the tag `release` uploads the tarballs to,
/// resolved from the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AssetsPlan {
    /// Name of the binary: the start of each tarball name, and what the
    /// tarball contains unless `dir` and `files` specify otherwise.
    pub bin: String,
    /// The first package's current version.
    pub version: String,
    /// The release tag the tarballs are uploaded to.
    pub tag: String,
    /// Whether any target is declared.
    pub has_assets: bool,
    /// The packslip the Release carries. When it is set, the Release that
    /// carries the tarballs also declares [`BUNDLE`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packslip: Option<PackslipPlan>,
    /// The build matrix.
    pub matrix: Matrix,
    /// How each target is prepared and built, by target id.
    #[serde(skip)]
    recipes: BTreeMap<String, Recipe>,
    /// What each target's tarball contains, by target id.
    #[serde(skip)]
    packs: BTreeMap<String, Pack>,
    /// The files written from a command's output into every tarball.
    #[serde(skip)]
    generated: Vec<Generated>,
}

/// The packslip a Release carries, as `packslip` declares it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackslipPlan {
    /// The manifest, from the directory verctl runs in. None when the
    /// packslip lists `bin` and no resource.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// How the tarballs are attested.
    pub attest: Attest,
}

/// The commands that produce a target's binary, with placeholders still in
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recipe {
    prepare: Vec<String>,
    build: Vec<String>,
}

/// What a target's tarball contains, with placeholders still in it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pack {
    /// The one built binary at this path, packed as `bin`.
    Binary(String),
    /// These paths under `dir`, each kept at its place under `dir`.
    Files {
        dir: String,
        files: Vec<String>,
        /// The key the list came from, such as `assets.linux-x64.files`,
        /// which a missing path names.
        list: String,
    },
}

/// A platform built into verctl. A repo that wants the usual values writes
/// only its name. Every field is a default the repo may override.
#[derive(Clone, Copy, Debug)]
struct DeclaredTargets {
    id: &'static str,
    labels: &'static [&'static str],
    os: &'static str,
    arch: &'static str,
    triple: &'static str,
}

const KNOWN: &[DeclaredTargets] = &[
    DeclaredTargets {
        id: "darwin-arm64",
        labels: &["xcode-27"],
        os: "darwin",
        arch: "arm64",
        triple: "aarch64-apple-darwin",
    },
    DeclaredTargets {
        id: "linux-x64",
        labels: &["ubuntu-26.04"],
        os: "linux",
        arch: "x64",
        triple: "x86_64-unknown-linux-gnu",
    },
];

fn known_ids() -> String {
    KNOWN
        .iter()
        .map(|known| known.id)
        .collect::<Vec<_>>()
        .join(", ")
}

const STOCK_PREPARE: &[&str] = &["rustup", "target", "add", "{triple}"];
const STOCK_BUILD: &[&str] = &[
    "cargo",
    "build",
    "--release",
    "--locked",
    "--target",
    "{triple}",
];
const STOCK_BINARY: &str = "target/{triple}/release/{bin}";

/// Resolves the declared targets, the first package's version, and its release
/// tag.
///
/// # Errors
///
/// Returns an error when:
///
/// - a declared runner is invalid;
/// - the config declares no packages;
/// - the first package's manifest cannot be read or its version parsed;
/// - the tag template cannot be rendered;
/// - an asset target names an undeclared runner;
/// - an asset target is outside the built-in set without declaring `runner`,
///   `os`, `arch`, and `triple`.
pub fn plan(config: &Config, root: &Path) -> Result<AssetsPlan> {
    runners::declared(config)?;
    let package = config
        .packages
        .first()
        .context("the config declares no packages")?;
    let version = package.current(config, root)?.version;
    let tag = config.tags.render(
        &version,
        config.tags.uses_name().then_some(package.name.as_str()),
    )?;
    let bin = config
        .assets
        .as_ref()
        .and_then(|assets| assets.bin.clone())
        .unwrap_or_else(|| package.name.clone());
    let assets = config.assets.clone().unwrap_or_default();
    let mut include = Vec::new();
    let mut packs = BTreeMap::new();
    let mut recipes = BTreeMap::new();
    for (id, spec) in &assets.targets {
        include.push(resolve_target(config, id, spec, &bin, &version)?);
        packs.insert(id.clone(), pack(&assets, id, spec));
        recipes.insert(id.clone(), recipe(&assets, spec));
    }
    Ok(AssetsPlan {
        bin,
        version: version.clone(),
        tag,
        has_assets: !include.is_empty(),
        packslip: config.packslip.as_ref().map(|packslip| PackslipPlan {
            manifest: packslip
                .manifest
                .as_ref()
                .map(|path| from_checkout(root, path)),
            attest: packslip.attest,
        }),
        matrix: Matrix { include },
        recipes,
        packs,
        generated: assets.generated,
    })
}

/// The manifest's path from the directory verctl runs in, which is the
/// checkout root in the release workflow. `.ctl/ver.yaml` writes the path
/// from the directory that contains `.ctl/`, so a config in a nested project
/// gets that project's directory in front, and the signing step finds it.
fn from_checkout(root: &Path, manifest: &Path) -> String {
    if root == Path::new(".") {
        return manifest.display().to_string();
    }
    root.join(manifest).display().to_string()
}

/// How a target is prepared and built: its own `prepare` and `build`, else the
/// shared ones, else the stock rust recipe. A custom `build`, the target's or
/// the shared one, drops the stock `prepare`, which only adds the rust target
/// that recipe builds for.
fn recipe(assets: &Assets, spec: &AssetTarget) -> Recipe {
    let custom_build = spec.build.is_some() || assets.build.is_some();
    let prepare = spec
        .prepare
        .clone()
        .or_else(|| assets.prepare.clone())
        .unwrap_or_else(|| {
            if custom_build {
                Vec::new()
            } else {
                strings(STOCK_PREPARE)
            }
        });
    let build = spec
        .build
        .clone()
        .or_else(|| assets.build.clone())
        .unwrap_or_else(|| strings(STOCK_BUILD));
    Recipe { prepare, build }
}

/// What target `id` packs: its own `files` under `dir`, else the shared
/// `files`, else the one `binary`.
fn pack(assets: &Assets, id: &str, spec: &AssetTarget) -> Pack {
    let Some(dir) = &assets.dir else {
        return Pack::Binary(
            assets
                .binary
                .clone()
                .unwrap_or_else(|| STOCK_BINARY.to_owned()),
        );
    };
    let (files, list) = match &spec.files {
        Some(files) => (files, format!("assets.{id}.files")),
        None => (&assets.files, "assets.files".to_owned()),
    };
    Pack::Files {
        dir: dir.display().to_string(),
        files: files
            .iter()
            .map(|file| file.display().to_string())
            .collect(),
        list,
    }
}

/// The matrix GitHub sees: the job name and the machine's labels, nothing else.
/// `os`, `arch`, and `triple` stay on this side of the boundary.
#[derive(Serialize)]
struct GithubRow {
    id: String,
    labels: Vec<String>,
}

#[derive(Serialize)]
struct GithubMatrix {
    include: Vec<GithubRow>,
}

/// Appends `has_assets`, `tag`, the GitHub-facing matrix, `version`,
/// `packslip`, and `packslip-attest` to the step output file `path`.
/// `packslip` is the manifest path, empty when none is set.
/// `packslip-attest` is `true`, `link`, or `false`, and empty when the config
/// sets no `packslip`, so a workflow signs only when it is not empty.
///
/// # Errors
///
/// Returns an error when the matrix cannot be encoded as JSON, or when the
/// file at `path` cannot be opened or written.
pub fn write_github_output(plan: &AssetsPlan, path: &Path) -> Result<()> {
    let include = plan
        .matrix
        .include
        .iter()
        .map(|row| GithubRow {
            id: row.id.clone(),
            labels: row.labels.clone(),
        })
        .collect();
    let manifest = plan
        .packslip
        .as_ref()
        .and_then(|packslip| packslip.manifest.as_deref())
        .unwrap_or_default();
    let attest = plan
        .packslip
        .as_ref()
        .map_or("", |packslip| packslip.attest.as_str());
    let extra = ctl_core::formatdoc! {"
        version={version}
        packslip={manifest}
        packslip-attest={attest}
    ", version = plan.version};
    write_matrix_output(path, plan.has_assets, &plan.tag, include, &extra)
}

/// One writer for both kinds of set, so a workflow reads `has_assets`, `tag`,
/// and `matrix` the same way from either.
fn write_matrix_output(
    path: &Path,
    has_assets: bool,
    tag: &str,
    include: Vec<GithubRow>,
    extra: &str,
) -> Result<()> {
    use ctl_core::formatdoc;
    let encoded = serde_json::to_string(&GithubMatrix { include }).context("encode matrix")?;
    let body = formatdoc! {"
        has_assets={has_assets}
        tag={tag}
        matrix={encoded}
    "};
    github::write_output(path, &format!("{body}{extra}"))
}

/// The prebuilt binary `build` packs for target `id`: `prebuilt` when the
/// target's triple is `built_for`, the triple it was compiled for, and none
/// otherwise, so the target compiles. A binary built for one triple is wrong
/// for a target of another, such as a glibc build in a musl tarball.
///
/// # Errors
///
/// Returns an error when `id` is not a target in `plan`.
pub fn prebuilt_for<'a>(
    plan: &AssetsPlan,
    id: &str,
    prebuilt: Option<&'a Path>,
    built_for: &str,
) -> Result<Option<&'a Path>> {
    let target = plan
        .matrix
        .include
        .iter()
        .find(|row| row.id == id)
        .with_context(|| format!("target {id:?} is not in assets"))?;
    Ok(prebuilt.filter(|_| target.triple == built_for))
}

/// The running verctl, which `release asset --prebuilt-self` packs for a
/// target of [`BUILD_TARGET`]. Only a verctl of the version `plan` releases
/// packs itself, so the verctl of an earlier release never ships as the new
/// tarball.
///
/// # Errors
///
/// Returns an error when `plan` releases another version than this verctl's,
/// or when the path of the running executable cannot be read.
pub fn own_build(plan: &AssetsPlan) -> Result<PathBuf> {
    let own = env!("CARGO_PKG_VERSION");
    anyhow::ensure!(
        plan.version == own,
        "--prebuilt-self packs verctl {own}, and the release is {release}: run the verctl this commit builds",
        release = plan.version
    );
    env::current_exe().context("the path of the running verctl")
}

/// Builds the target `id` and writes a tarball to `root`. The tarball contains
/// its binary, or the target's `files` under `dir`, or the shared ones.
///
/// With `prebuilt`, nothing is built: neither `prepare` nor `build` runs, and
/// the tarball contains that file as `bin`. The file is staged in
/// `.verctl-prebuilt-{id}` under `root`, beside the tarball, and removed after
/// `tar` runs.
///
/// # Errors
///
/// Returns an error when:
///
/// - `id` is not a target in `plan`;
/// - the prepare, build, or `tar` command cannot run, times out, or exits
///   unsuccessfully;
/// - the release binary, or a path the target's `files` list contains, is
///   missing after the build;
/// - a path is not valid UTF-8;
/// - `prebuilt` is given and the target packs `files` under `dir`, because a
///   prebuilt binary replaces only the one-binary pack;
/// - `prebuilt` is given and is not a file, or cannot be staged.
pub fn build(plan: &AssetsPlan, id: &str, root: &Path, prebuilt: Option<&Path>) -> Result<PathBuf> {
    let target = plan
        .matrix
        .include
        .iter()
        .find(|row| row.id == id)
        .with_context(|| format!("target {id:?} is not in assets"))?;
    let pack = plan
        .packs
        .get(id)
        .with_context(|| format!("target {id:?} is not in assets"))?;
    let (dir, files, binary) = match prebuilt {
        Some(binary) => {
            let dir = stage_prebuilt(plan, id, pack, binary, root)?;
            let staged = dir.join(&plan.bin);
            (dir, vec![plan.bin.clone()], staged)
        }
        None => compile(plan, target, pack, root)?,
    };
    let tarball = root.join(&target.asset);
    let packed =
        generate(plan, target, &dir, &binary, files).and_then(|files| tar(&tarball, &dir, files));
    if prebuilt.is_some() {
        let removed = fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()));
        packed?;
        removed?;
    } else {
        packed?;
    }
    Ok(tarball)
}

/// Writes `tarball` containing `files` from `dir`. A staged prebuilt directory
/// is removed after this returns, whatever it returns, and the caller reports
/// this error before a failed removal.
fn tar(tarball: &Path, dir: &Path, files: Vec<String>) -> Result<()> {
    let mut tar = process::argv(&[
        "tar",
        "czf",
        tarball.to_str().context("tarball path")?,
        "-C",
        dir.to_str().context("dir")?,
        "--",
    ]);
    tar.extend(files);
    process::run_inherit(&tar, Duration::from_mins(2)).context("tar")?;
    Ok(())
}

/// Runs the target's `prepare` and `build`, then returns the directory its
/// tarball is cut from, the entries it contains, and the binary the build made.
/// A target that packs `files` under `dir` has the binary at `dir/{bin}`.
fn compile(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    pack: &Pack,
    root: &Path,
) -> Result<(PathBuf, Vec<String>, PathBuf)> {
    let ctx = target_ctx(plan, target);
    let recipe = plan
        .recipes
        .get(&target.id)
        .with_context(|| format!("target {:?} is not in assets", target.id))?;
    if !recipe.prepare.is_empty() {
        let prepare = expand(&recipe.prepare, &ctx);
        process::run_inherit(&prepare, BUILD_TIMEOUT).context("assets.prepare")?;
    }
    let build = expand(&recipe.build, &ctx);
    process::run_inherit(&build, BUILD_TIMEOUT).context("assets.build")?;
    match pack {
        Pack::Binary(binary) => {
            let binary = root.join(expand_one(binary, &ctx));
            anyhow::ensure!(
                binary.is_file(),
                "missing release binary {}",
                binary.display()
            );
            let dir = binary.parent().context("binary parent")?.to_path_buf();
            Ok((dir, vec![plan.bin.clone()], binary))
        }
        Pack::Files { dir, files, list } => {
            let dir = root.join(expand_one(dir, &ctx));
            let files = expand(files, &ctx);
            for file in &files {
                let packed = dir.join(file);
                anyhow::ensure!(
                    packed.exists(),
                    "{list}: {} is missing after the build",
                    packed.display()
                );
            }
            let binary = dir.join(&plan.bin);
            Ok((dir, files, binary))
        }
    }
}

/// Writes each `generated` file under `dir` from the output of its command,
/// and returns `files` with their paths added, so the tarball packs them
/// beside what the build made. `{binary}` is `binary`.
fn generate(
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
        if entry.run.iter().any(|part| part.contains("{binary}")) {
            anyhow::ensure!(
                binary.is_file(),
                "assets.generated {relative}: {} is not a file, and its `run` uses it as {{binary}}",
                binary.display()
            );
        }
        let content = process::run_limited(&expand(&entry.run, &ctx), &[], BUILD_TIMEOUT)
            .with_context(|| format!("assets.generated {relative}"))?;
        write_new_file(dir, &relative, &content)
            .with_context(|| format!("assets.generated {relative}"))?;
        files.push(relative);
    }
    Ok(files)
}

/// Writes `content` to `relative`, a path of plain components, under `dir` as
/// a new regular file, making the directories on the way, and refuses a path
/// whose directory is a link, so the file cannot land outside `dir`.
///
/// A regular file already at the path, left by an earlier run in the same
/// tree, is removed first. Anything else there fails the write.
fn write_new_file(dir: &Path, relative: &str, content: &str) -> Result<()> {
    let mut at = dir.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        if parts.peek().is_none() {
            break;
        }
        match fs::symlink_metadata(&at) {
            Ok(meta) => anyhow::ensure!(
                meta.is_dir(),
                "{} is a link or a file, not a directory",
                at.display()
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&at).with_context(|| format!("create {}", at.display()))?;
            }
            Err(error) => return Err(error).with_context(|| at.display().to_string()),
        }
    }
    match fs::symlink_metadata(&at) {
        Ok(meta) if meta.is_file() => {
            fs::remove_file(&at).with_context(|| format!("remove {}", at.display()))?;
        }
        Ok(_) => anyhow::bail!(
            "{} is a link, a directory, or a device, not a regular file an earlier run left",
            at.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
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

/// Copies `binary` as `bin`, mode `0755`, into a fresh directory under `root`
/// and returns that directory.
fn stage_prebuilt(
    plan: &AssetsPlan,
    id: &str,
    pack: &Pack,
    binary: &Path,
    root: &Path,
) -> Result<PathBuf> {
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
    let staged = dir.join(&plan.bin);
    fs::copy(binary, &staged).with_context(|| format!("stage {}", binary.display()))?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))
        .with_context(|| format!("chmod {}", staged.display()))?;
    Ok(dir)
}

/// One target of a vendored set: its platform name, the machine that builds
/// it, and the archive it writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VendoredTarget {
    /// The target's key under `targets`, such as `linux-x64`: `{id}`.
    pub id: String,
    /// The machine as declared, for the grid. `runs-on:` gets `labels`.
    pub machine: String,
    /// The `runs-on:` labels of the machine that builds this target.
    pub labels: Vec<String>,
    /// File name of the archive.
    pub asset: String,
}

/// What a vendored set builds and uploads, resolved from the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VendoredPlan {
    /// The set's key under `vendored`: `{name}`.
    pub name: String,
    /// The upstream version the set declares.
    pub version: String,
    /// The release tag the archives are uploaded to.
    pub tag: String,
    /// One entry per target.
    pub targets: Vec<VendoredTarget>,
    #[serde(skip)]
    build: Vec<String>,
    #[serde(skip)]
    dir: String,
    #[serde(skip)]
    files: Vec<String>,
    #[serde(skip)]
    notes: Option<PathBuf>,
}

/// Where a vendored target's archive and checksum landed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VendoredUpload {
    /// The Release's HTML URL.
    pub release: String,
    /// The archive's download URL, or `already <name>`.
    pub archive: String,
    /// The checksum file's download URL, or `already <name>`.
    pub checksum: String,
}

/// Resolves the vendored set `name`: its tag, and each target's machine and
/// archive name.
///
/// # Errors
///
/// Returns an error when `vendored` declares no set `name`, or when a target's
/// machine declares an invalid label set.
pub fn plan_vendored(config: &Config, name: &str) -> Result<VendoredPlan> {
    let set = config.vendored.get(name).with_context(|| {
        format!(
            "vendored declares no set {name:?} (declared: {})",
            config
                .vendored
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    let mut targets = Vec::new();
    for (id, target) in &set.targets {
        let machine = runners::one(config, "vendored target", id, &target.runner)?;
        targets.push(VendoredTarget {
            id: id.clone(),
            machine: machine.name,
            labels: machine.labels,
            asset: expand_one(&set.archive, &vendored_ctx(name, &set.version, id)),
        });
    }
    Ok(VendoredPlan {
        name: name.to_owned(),
        version: set.version.clone(),
        tag: expand_one(&set.tag, &vendored_ctx(name, &set.version, "")),
        targets,
        build: set.build.clone(),
        dir: set.dir.display().to_string(),
        files: set
            .files
            .iter()
            .map(|file| file.display().to_string())
            .collect(),
        notes: set.notes.clone(),
    })
}

/// The placeholders a vendored template may use. The tag names one Release
/// for every target, so it is rendered with an empty `id`.
fn vendored_ctx(name: &str, version: &str, id: &str) -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("name", name.to_owned()),
        ("version", version.to_owned()),
        ("id", id.to_owned()),
    ])
}

/// Appends `has_assets`, `tag`, and the matrix of a vendored set to the step
/// output file `path`, in the same shape as [`write_github_output`].
///
/// # Errors
///
/// Returns an error when the matrix cannot be encoded as JSON, or when the
/// file at `path` cannot be opened or written.
pub fn write_vendored_github_output(plan: &VendoredPlan, path: &Path) -> Result<()> {
    let include = plan
        .targets
        .iter()
        .map(|target| GithubRow {
            id: target.id.clone(),
            labels: target.labels.clone(),
        })
        .collect();
    write_matrix_output(path, !plan.targets.is_empty(), &plan.tag, include, "")
}

/// Runs the set's `build` for target `id`, then packs the listed files of
/// `dir` into the target's archive. Each file keeps its place under `dir`.
/// The archive goes to `root`.
///
/// # Errors
///
/// Returns an error when:
///
/// - `id` is not a target of the set;
/// - the build or `tar` cannot run, times out, or exits unsuccessfully;
/// - a listed file is missing after the build;
/// - a path is not valid UTF-8.
pub fn build_vendored(plan: &VendoredPlan, id: &str, root: &Path) -> Result<PathBuf> {
    let target = plan
        .targets
        .iter()
        .find(|target| target.id == id)
        .with_context(|| format!("target {id:?} is not in vendored.{}", plan.name))?;
    let ctx = vendored_ctx(&plan.name, &plan.version, id);
    if !plan.build.is_empty() {
        process::run_inherit(&expand(&plan.build, &ctx), BUILD_TIMEOUT)
            .with_context(|| format!("vendored.{}.build", plan.name))?;
    }
    let dir = root.join(expand_one(&plan.dir, &ctx));
    let files = expand(&plan.files, &ctx);
    for file in &files {
        let packed = dir.join(file);
        anyhow::ensure!(
            packed.exists(),
            "vendored.{}: {} is missing after the build",
            plan.name,
            packed.display()
        );
    }
    let archive = root.join(&target.asset);
    let mut tar = process::argv(&[
        "tar",
        "czf",
        archive.to_str().context("archive path")?,
        "-C",
        dir.to_str().context("dir")?,
    ]);
    tar.extend(files);
    process::run_inherit(&tar, Duration::from_mins(2)).context("tar")?;
    Ok(archive)
}

/// Creates the set's Release at HEAD when it is missing, uploads `archive`,
/// then uploads `<archive>.sha256` written from the digest GitHub reports for
/// the stored archive. An asset the Release already has is reported as
/// `already`.
///
/// # Errors
///
/// Returns an error when:
///
/// - no token is set;
/// - the GitHub repository or HEAD cannot be read;
/// - the notes file cannot be read;
/// - the Release cannot be read or created;
/// - an upload fails;
/// - GitHub reports no digest for the archive;
/// - the checksum file cannot be written.
pub fn upload_vendored(plan: &VendoredPlan, root: &Path, archive: &Path) -> Result<VendoredUpload> {
    let token = release::resolve_token()?;
    let repo = github::repo(root)?;
    let notes = match &plan.notes {
        Some(path) => fs::read_to_string(root.join(path))
            .with_context(|| format!("vendored.{}.notes {}", plan.name, path.display()))?,
        None => String::new(),
    };
    let sha = git::head_sha(root)?;
    let release = github::ensure_vendored_release(&token, &repo, &plan.tag, &notes, &sha)?;
    let uploaded = github::upload_release_asset(&token, &repo, &plan.tag, archive)?;
    let name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .context("archive name")?;
    let digest = github::asset_sha256(&token, &repo, &plan.tag, name)?;
    let checksum = archive.with_file_name(format!("{name}.sha256"));
    fs::write(&checksum, checksum_line(&digest, name))
        .with_context(|| checksum.display().to_string())?;
    let checksum_uploaded = github::upload_release_asset(&token, &repo, &plan.tag, &checksum)?;
    Ok(VendoredUpload {
        release,
        archive: uploaded,
        checksum: checksum_uploaded,
    })
}

/// One `sha256sum` line: the digest, two spaces, the file name.
fn checksum_line(digest: &str, name: &str) -> String {
    format!("{digest}  {name}\n")
}

fn resolve_target(
    config: &Config,
    id: &str,
    spec: &AssetTarget,
    bin: &str,
    version: &str,
) -> Result<MatrixTarget> {
    let known = KNOWN.iter().find(|known| known.id == id);
    // A target outside the built-in set describes a platform verctl has no
    // defaults for, so it must describe all of it. A partial record would
    // reach `cargo build --target ""`.
    let Some(known) = known else {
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
        return Ok(MatrixTarget {
            id: id.to_owned(),
            machine: machine.name,
            labels: machine.labels,
            os: os.to_owned(),
            arch: arch.to_owned(),
            triple: triple.to_owned(),
            asset: tarball_name(spec.tarball.as_deref(), bin, version, os, arch),
        });
    };
    let (machine, labels) = match spec.runner.as_deref() {
        Some(runner) => {
            let machine = runners::one(config, "asset target", id, runner)?;
            (machine.name, machine.labels)
        }
        None => (known.labels.join(", "), strings(known.labels)),
    };
    let os = spec.os.as_deref().unwrap_or(known.os);
    let arch = spec.arch.as_deref().unwrap_or(known.arch);
    let triple = spec.triple.as_deref().unwrap_or(known.triple);
    Ok(MatrixTarget {
        id: id.to_owned(),
        machine,
        labels,
        os: os.to_owned(),
        arch: arch.to_owned(),
        triple: triple.to_owned(),
        asset: tarball_name(spec.tarball.as_deref(), bin, version, os, arch),
    })
}

/// The file name of the tarball for a target at `version`, as the plan names
/// it: `template`, or `{bin}_{version}_{os}_{arch}.tar.gz` when the target sets
/// none, with `macos` for `darwin`, the one rename.
/// Every place that names a tarball goes through here, so a target's
/// `tarball` is read once.
/// A release at an earlier version names its own tarballs, not HEAD's.
pub(crate) fn tarball_name(
    template: Option<&str>,
    bin: &str,
    version: &str,
    os: &str,
    arch: &str,
) -> String {
    let os = if os == "darwin" { "macos" } else { os };
    template
        .unwrap_or(DEFAULT_TARBALL)
        .replace("{bin}", bin)
        .replace("{version}", version)
        .replace("{os}", os)
        .replace("{arch}", arch)
}

/// The os and arch a target's tarball name renders: the target's own, else its
/// built-in record's. `None` for a target outside the built-in set that names
/// no os or no arch, which fails when the assets are planned.
fn platform<'a>(id: &str, spec: &'a AssetTarget) -> Option<(&'a str, &'a str)> {
    let known = KNOWN.iter().find(|known| known.id == id);
    let os = spec.os.as_deref().or(known.map(|known| known.os))?;
    let arch = spec.arch.as_deref().or(known.map(|known| known.arch))?;
    Some((os, arch))
}

/// The ids of two targets that render one tarball name, with that name, or
/// `None` when every target has its own.
///
/// The name is rendered with `{version}` left in place: two names that match
/// at one version match at every version, so the load can refuse the pair
/// before any manifest is read.
pub(crate) fn tarball_clash(assets: &Assets, bin: &str) -> Option<(String, String, String)> {
    let mut named: BTreeMap<String, &str> = BTreeMap::new();
    for (id, spec) in &assets.targets {
        let Some((os, arch)) = platform(id, spec) else {
            continue;
        };
        let name = tarball_name(spec.tarball.as_deref(), bin, "{version}", os, arch);
        if let Some(first) = named.insert(name.clone(), id) {
            return Some((first.to_owned(), id.clone(), name));
        }
    }
    None
}

/// The target triple a target builds for: its own, else its built-in
/// record's. `None` for a target outside the built-in set that names none,
/// which fails when the assets are planned.
fn triple<'a>(id: &str, spec: &'a AssetTarget) -> Option<&'a str> {
    let known = KNOWN.iter().find(|known| known.id == id);
    spec.triple.as_deref().or(known.map(|known| known.triple))
}

/// The placeholders an `assets.generated` path may use.
const GENERATED_PLACEHOLDERS: [&str; 5] = ["{bin}", "{id}", "{os}", "{arch}", "{triple}"];

/// The first reason an `assets.generated` path of `assets` is wrong, in the
/// words the load reports, or `None` when every path is sound.
///
/// Each path is expanded for each target, since `{id}` and `{triple}` give a
/// target its own file. A path must stay inside the tarball, name one file in
/// plain ASCII, and neither equal nor contain nor sit under another path of
/// the target or a file its tarball packs, such as `bin`. Paths are compared
/// without `.` components and repeated separators, and with case folded,
/// because macOS file systems ignore case. A target outside the built-in set
/// that names no os, arch, or triple is skipped: planning refuses it.
pub(crate) fn generated_problem(assets: &Assets, bin: &str) -> Option<String> {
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
        } else {
            vec![bin.to_owned()]
        };
        let mut seen: Vec<(usize, Vec<String>)> = Vec::new();
        for (at, entry) in assets.generated.iter().enumerate() {
            let expanded = expand_one(&entry.path, &ctx);
            let named = format!("assets.generated[{at}].path {:?} (target {id})", entry.path);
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

/// Why `path` could leave the tarball or name a file two ways, or `None`.
fn unsafe_path(path: &str) -> Option<String> {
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
/// a repeated separator. Their case is kept, as the file system keeps it.
fn components(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

/// [`components`] with ASCII case folded, which is how two paths are told to
/// name one file on a file system that ignores case.
fn plain_parts(path: &str) -> Vec<String> {
    components(path)
        .into_iter()
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Whether one of the two component lists equals or begins with the other.
fn overlaps(left: &[String], right: &[String]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

fn target_ctx(plan: &AssetsPlan, target: &MatrixTarget) -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("bin", plan.bin.clone()),
        ("version", plan.version.clone()),
        ("id", target.id.clone()),
        ("os", target.os.clone()),
        ("arch", target.arch.clone()),
        ("triple", target.triple.clone()),
    ])
}

fn expand(parts: &[String], ctx: &BTreeMap<&str, String>) -> Vec<String> {
    parts.iter().map(|part| expand_one(part, ctx)).collect()
}

fn expand_one(part: &str, ctx: &BTreeMap<&str, String>) -> String {
    let mut out = part.to_owned();
    for (key, value) in ctx {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::{env, fs};

    use anyhow::Result;

    use super::{STOCK_BUILD, STOCK_PREPARE, plan, strings};
    use crate::config::Config;

    /// `text` with every line indented by `spaces`, so a block written at the
    /// left margin can sit under a key.
    fn indented(text: &str, spaces: usize) -> String {
        let pad = " ".repeat(spaces);
        text.lines()
            .map(|line| [pad.as_str(), line, "\n"].concat())
            .collect()
    }

    fn load(yaml: &str) -> Result<Config> {
        Config::parse(yaml)
    }

    const REGISTRY: &str = indoc::indoc! {"
        packages:
          - name: verctl
            path: Cargo.toml

        runners:
          big:
            labels: [self-hosted, linux, x64]
          macos15:
            labels: [macos-15]
          arm:
            labels: [ubuntu-26.04-arm]
    "};

    fn with(extra: &str) -> Result<Config> {
        load(&format!("{REGISTRY}{extra}"))
    }

    fn write_cargo(root: &Path, version: &str) {
        fs::write(
            root.join("Cargo.toml"),
            indoc::formatdoc! {r#"
                [package]
                version = "{version}"
            "#},
        )
        .unwrap();
    }

    fn planned(config: &Config, version: &str) -> Result<super::AssetsPlan> {
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), version);
        plan(config, root.path())
    }

    /// The format `sha256sum --check` reads: digest, two spaces, file name.
    #[test]
    fn a_checksum_line_is_what_sha256sum_reads() {
        assert_eq!(
            super::checksum_line("abc123", "lib-1.0.0-linux-x64.tar.gz"),
            "abc123  lib-1.0.0-linux-x64.tar.gz\n"
        );
    }

    #[test]
    fn omitted_assets_means_no_native_jobs() {
        let config = load(indoc::indoc! {"
            packages:
              - name: ctl-core
                path: Cargo.toml
        "})
        .unwrap();
        let plan = planned(&config, "0.0.1").unwrap();
        assert!(!plan.has_assets);
        assert_eq!(plan.matrix.include.len(), 0);
        assert_eq!(plan.tag, "v0.0.1");
    }

    #[test]
    fn assets_tag_follows_the_declared_template() {
        let config = load(indoc::indoc! {r#"
            packages:
              - name: ctl-core
                path: Cargo.toml
            tags:
              template: "{name}@{version}"
            assets:
              linux-x64: {}
        "#})
        .unwrap();
        let plan = planned(&config, "0.0.1").unwrap();
        assert_eq!(plan.tag, "ctl-core@0.0.1");
    }

    #[test]
    fn a_built_in_target_needs_only_its_name() {
        let config = with("assets:\n  linux-x64: {}\n").unwrap();
        let plan = planned(&config, "1.2.3").unwrap();
        assert!(plan.has_assets);
        assert_eq!(plan.matrix.include.len(), 1);
        assert_eq!(plan.matrix.include[0].id, "linux-x64");
        assert_eq!(plan.matrix.include[0].labels, ["ubuntu-26.04"]);
        assert_eq!(
            plan.matrix.include[0].asset,
            "verctl_1.2.3_linux_x64.tar.gz"
        );
    }

    #[test]
    fn a_declared_machine_beats_the_built_in_one() {
        let config = with(indoc::indoc! {"
            assets:
              darwin-arm64:
                runner: macos15
        "})
        .unwrap();
        let plan = planned(&config, "0.0.1").unwrap();
        assert_eq!(plan.matrix.include[0].labels, ["macos-15"]);
        assert_eq!(plan.matrix.include[0].machine, "macos15");
        assert_eq!(plan.matrix.include[0].triple, "aarch64-apple-darwin");
    }

    #[test]
    fn a_multi_label_machine_reaches_the_matrix_whole() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64:
                runner: big
        "})
        .unwrap();
        let plan = planned(&config, "0.0.1").unwrap();
        assert_eq!(
            plan.matrix.include[0].labels,
            ["self-hosted", "linux", "x64"]
        );
    }

    #[test]
    fn a_user_defined_target_needs_the_whole_record() {
        let config = with(indoc::indoc! {"
            assets:
              linux-arm64:
                runner: arm
                os: linux
                arch: arm64
                triple: aarch64-unknown-linux-gnu
        "})
        .unwrap();
        let plan = planned(&config, "0.0.2").unwrap();
        assert_eq!(plan.matrix.include[0].triple, "aarch64-unknown-linux-gnu");
        assert_eq!(plan.matrix.include[0].labels, ["ubuntu-26.04-arm"]);
        assert_eq!(
            plan.matrix.include[0].asset,
            "verctl_0.0.2_linux_arm64.tar.gz"
        );
    }

    #[test]
    fn a_partial_unknown_target_no_longer_builds_an_empty_triple() {
        let config = with(indoc::indoc! {"
            assets:
              linux-arm64:
                runner: arm
        "})
        .unwrap();
        let err = planned(&config, "0.0.1").unwrap_err();
        assert!(
            format!("{err:#}").contains("runner, os, arch, triple"),
            "{err:#}"
        );
    }

    #[test]
    fn an_unknown_target_alone_names_the_built_ins() {
        let config = with("assets:\n  windows-x64: {}\n").unwrap();
        let err = planned(&config, "0.0.1").unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("runner, os, arch, triple"), "{text}");
        assert!(text.contains("darwin-arm64, linux-x64"), "{text}");
    }

    #[test]
    fn an_undeclared_machine_is_rejected() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64:
                runner: nope
        "})
        .unwrap();
        let err = planned(&config, "0.0.1").unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("not declared in runners"), "{text}");
        assert!(text.contains("arm, big, macos15"), "{text}");
    }

    #[test]
    fn a_target_takes_no_runners_list() {
        let err = Config::parse(&format!(
            "{REGISTRY}{}",
            indoc::indoc! {"
                assets:
                  linux-x64:
                    runners: [big]
            "}
        ))
        .unwrap_err();
        assert!(format!("{err:#}").contains("runners"), "{err:#}");
    }

    #[test]
    fn two_targets_and_the_shared_recipe() {
        let config = with(indoc::indoc! {"
            assets:
              bin: verctl
              darwin-arm64: {}
              linux-x64: {}
        "})
        .unwrap();
        let plan = planned(&config, "0.0.1").unwrap();
        assert_eq!(
            plan.matrix
                .include
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["darwin-arm64", "linux-x64"]
        );
        assert_eq!(
            plan.matrix.include[0].asset,
            "verctl_0.0.1_macos_arm64.tar.gz"
        );
        assert_eq!(plan.matrix.include[0].labels, ["xcode-27"]);
    }

    /// A target's own `files` replace the shared list for that target alone.
    #[test]
    fn a_target_packs_its_own_files() {
        let config = with(indoc::indoc! {"
            assets:
              dir: out/{triple}
              files: [bench, proof]
              darwin-arm64:
                files: [proof]
              linux-x64: {}
        "})
        .unwrap();
        let plan = planned(&config, "0.0.1").unwrap();
        let files = |dir: &str, files: &[&str], list: &str| super::Pack::Files {
            dir: dir.to_owned(),
            files: super::strings(files),
            list: list.to_owned(),
        };
        assert_eq!(
            plan.packs,
            BTreeMap::from([
                (
                    "darwin-arm64".to_owned(),
                    files("out/{triple}", &["proof"], "assets.darwin-arm64.files"),
                ),
                (
                    "linux-x64".to_owned(),
                    files("out/{triple}", &["bench", "proof"], "assets.files"),
                ),
            ])
        );
    }

    #[test]
    fn github_matrix_is_only_id_and_labels() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64: {}
              darwin-arm64: {}
        "})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "0.0.1");
        let plan = plan(&config, root.path()).unwrap();
        let out = root.path().join("out");
        super::write_github_output(&plan, &out).unwrap();
        let text = fs::read_to_string(&out).unwrap();
        let matrix_line = text
            .lines()
            .find(|line| line.starts_with("matrix="))
            .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(matrix_line.trim_start_matches("matrix=")).unwrap();
        let first = &json["include"][0];
        assert_eq!(first["id"], "darwin-arm64");
        assert_eq!(first["labels"][0], "xcode-27");
        assert!(first.get("triple").is_none(), "{first}");
        assert!(first.get("asset").is_none(), "{first}");
        assert!(first.get("machine").is_none(), "{first}");
        assert!(text.contains("has_assets=true\n"), "{text}");
    }

    #[test]
    fn github_output_is_one_assignment_per_line() {
        let config = load(indoc::indoc! {"
            packages:
              - name: verctl
                path: Cargo.toml
        "})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "0.0.1");
        let plan = plan(&config, root.path()).unwrap();
        let out = root.path().join("out");
        super::write_github_output(&plan, &out).unwrap();
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("has_assets=false\n"), "{text}");
        assert!(text.contains("tag=v0.0.1\n"), "{text}");
        assert!(text.contains("matrix={\"include\":[]}"), "{text}");
        assert!(!text.contains("triple"), "{text}");
    }

    /// A root containing `config`'s plan and a prebuilt file that is not
    /// executable, so a mode of `0755` in the tarball comes from `build`.
    fn prebuilt_root(extra: &str) -> (tempfile::TempDir, super::AssetsPlan, PathBuf) {
        let config = with(extra).unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "1.2.3");
        let planned = plan(&config, root.path()).unwrap();
        let prebuilt = root.path().join("input-verctl");
        fs::write(&prebuilt, "binary").unwrap();
        (root, planned, prebuilt)
    }

    fn listing(tarball: &Path) -> String {
        let output = Command::new("tar")
            .arg("tvzf")
            .arg(tarball)
            .output()
            .unwrap();
        assert!(output.status.success(), "tar tvzf {}", tarball.display());
        String::from_utf8(output.stdout).unwrap()
    }

    /// A build recipe that fails proves `prepare` and `build` never ran.
    #[test]
    fn a_prebuilt_binary_is_packed_without_a_build() {
        let (root, planned, prebuilt) = prebuilt_root(indoc::indoc! {r#"
            assets:
              build: ["false"]
              binary: out/{bin}
              linux-x64: {}
        "#});
        let tarball = super::build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap();
        assert_eq!(tarball, root.path().join("verctl_1.2.3_linux_x64.tar.gz"));
        let listed = listing(&tarball);
        assert_eq!(listed.lines().count(), 1, "{listed}");
        assert!(listed.starts_with("-rwxr-xr-x"), "{listed}");
        assert!(listed.trim_end().ends_with(" verctl"), "{listed}");
        assert!(!root.path().join(".verctl-prebuilt-linux-x64").exists());
    }

    #[test]
    fn a_prebuilt_binary_replaces_only_the_one_binary_pack() {
        let (root, planned, prebuilt) = prebuilt_root(indoc::indoc! {r#"
            assets:
              build: ["false"]
              dir: out/{triple}
              files: [verctl, LICENSE]
              linux-x64: {}
        "#});
        let err = super::build(&planned, "linux-x64", root.path(), Some(&prebuilt)).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("\"linux-x64\""), "{text}");
        assert!(text.contains("--prebuilt-self"), "{text}");
        assert!(!root.path().join("verctl_1.2.3_linux_x64.tar.gz").exists());
    }

    #[test]
    fn a_missing_prebuilt_path_is_rejected() {
        let (root, planned, _) = prebuilt_root(indoc::indoc! {r#"
            assets:
              build: ["false"]
              binary: out/{bin}
              linux-x64: {}
        "#});
        let missing = root.path().join("absent");
        let err = super::build(&planned, "linux-x64", root.path(), Some(&missing)).unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("is not a file"), "{text}");
        assert!(text.contains("absent"), "{text}");
    }

    fn extract(tarball: &Path, name: &str) -> String {
        let output = Command::new("tar")
            .arg("xzOf")
            .arg(tarball)
            .arg(name)
            .output()
            .unwrap();
        assert!(output.status.success(), "tar xzOf {}", tarball.display());
        String::from_utf8(output.stdout).unwrap()
    }

    /// The artifact a release run downloads is the glibc build of its runner,
    /// so it packs for the glibc target of that runner and for no other. The
    /// musl target of the same os and arch compiles with its own recipe.
    #[test]
    fn a_musl_target_ignores_a_glibc_prebuilt_and_compiles() {
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "1.2.3");
        let out = root.path().join("out");
        let config = with(&indoc::formatdoc! {r#"
            assets:
              binary: {out}/{{bin}}
              linux-x64: {{}}
              linux-x64-musl:
                runner: big
                os: linux
                arch: x64
                triple: x86_64-unknown-linux-musl
                tarball: "{{bin}}_{{version}}_linux_x64_musl.tar.gz"
                prepare: [mkdir, -p, "{out}"]
                build: [sh, -c, "printf compiled > {out}/verctl"]
        "#, out = out.display()})
        .unwrap();
        let planned = plan(&config, root.path()).unwrap();
        let prebuilt = root.path().join("input-verctl");
        fs::write(&prebuilt, "glibc").unwrap();
        let glibc = "x86_64-unknown-linux-gnu";

        let for_glibc = super::prebuilt_for(&planned, "linux-x64", Some(&prebuilt), glibc).unwrap();
        assert_eq!(for_glibc, Some(prebuilt.as_path()));
        let tarball = super::build(&planned, "linux-x64", root.path(), for_glibc).unwrap();
        assert_eq!(extract(&tarball, "verctl"), "glibc");

        let for_musl =
            super::prebuilt_for(&planned, "linux-x64-musl", Some(&prebuilt), glibc).unwrap();
        assert_eq!(for_musl, None);
        let tarball = super::build(&planned, "linux-x64-musl", root.path(), for_musl).unwrap();
        assert_eq!(
            tarball,
            root.path().join("verctl_1.2.3_linux_x64_musl.tar.gz")
        );
        assert_eq!(extract(&tarball, "verctl"), "compiled");
    }

    /// Without `--prebuilt-self` every target compiles, and a target the plan
    /// lacks fails, naming it.
    #[test]
    fn no_prebuilt_compiles_and_an_unknown_target_fails() {
        let (_root, planned, prebuilt) = prebuilt_root(indoc::indoc! {r"
            assets:
              binary: out/{bin}
              linux-x64: {}
        "});
        let none =
            super::prebuilt_for(&planned, "linux-x64", None, "x86_64-unknown-linux-gnu").unwrap();
        assert_eq!(none, None);
        let error = super::prebuilt_for(
            &planned,
            "absent",
            Some(&prebuilt),
            "x86_64-unknown-linux-gnu",
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("absent"), "{error:#}");
    }

    /// The running verctl packs itself only for a release of its own version,
    /// so an earlier release's verctl never ships as the new tarball.
    #[test]
    fn own_build_packs_only_at_its_own_version() {
        let config = with(indoc::indoc! {r"
            assets:
              linux-x64: {}
        "})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), env!("CARGO_PKG_VERSION"));
        let planned = plan(&config, root.path()).unwrap();
        assert_eq!(
            super::own_build(&planned).unwrap(),
            env::current_exe().unwrap()
        );
        write_cargo(root.path(), "9.9.9");
        let planned = plan(&config, root.path()).unwrap();
        let text = format!("{:#}", super::own_build(&planned).unwrap_err());
        assert!(
            text.contains(&format!(
                "--prebuilt-self packs verctl {}, and the release is 9.9.9",
                env!("CARGO_PKG_VERSION")
            )),
            "{text}"
        );
    }

    /// `build.rs` exports the triple Cargo compiles for, which names a real
    /// target: an arch, a vendor or os, and more.
    #[test]
    fn the_build_target_is_cargos_target_triple() {
        assert!(
            super::BUILD_TARGET.split('-').count() >= 3,
            "{}",
            super::BUILD_TARGET
        );
    }

    #[test]
    fn two_targets_with_one_tarball_name_fail_the_load_naming_both() {
        let error = with(indoc::indoc! {r"
            assets:
              linux-x64: {}
              linux-x64-musl:
                runner: big
                os: linux
                arch: x64
                triple: x86_64-unknown-linux-musl
        "})
        .expect_err("the default name is shared");
        let text = format!("{error:#}");
        assert!(text.contains("assets.linux-x64"), "{text}");
        assert!(text.contains("assets.linux-x64-musl"), "{text}");
        assert!(text.contains("verctl_{version}_linux_x64.tar.gz"), "{text}");
    }

    #[test]
    fn a_tarball_template_gives_each_target_its_own_name() {
        let config = with(indoc::indoc! {r#"
            assets:
              darwin-arm64: {}
              linux-x64: {}
              linux-x64-musl:
                runner: big
                os: linux
                arch: x64
                triple: x86_64-unknown-linux-musl
                tarball: "{bin}_{version}_linux_x64_musl.tar.gz"
        "#})
        .unwrap();
        let plan = planned(&config, "1.2.3").unwrap();
        let names: Vec<&str> = plan
            .matrix
            .include
            .iter()
            .map(|row| row.asset.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "verctl_1.2.3_macos_arm64.tar.gz",
                "verctl_1.2.3_linux_x64.tar.gz",
                "verctl_1.2.3_linux_x64_musl.tar.gz",
            ]
        );
    }

    #[test]
    fn a_tarball_template_is_a_plain_tar_gz_name_with_known_placeholders() {
        for (template, said) in [
            ("{bin}_{id}.tar.gz", "{bin}, {version}, {os}, {arch}"),
            ("{bin}.zip", ".tar.gz"),
            ("dist/{bin}.tar.gz", "one file name"),
        ] {
            let error = with(&indoc::formatdoc! {r#"
                assets:
                  linux-x64:
                    tarball: "{template}"
            "#})
            .expect_err(template);
            let text = format!("{error:#}");
            assert!(text.contains(said), "{template}: {text}");
        }
    }

    #[test]
    fn a_packslip_adds_its_manifest_to_the_github_output() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64: {}
            packslip: { manifest: .ctl/packslip.toml }
        "})
        .unwrap();
        let plan = planned(&config, "1.2.3").unwrap();
        let manifest = plan
            .packslip
            .as_ref()
            .and_then(|packslip| packslip.manifest.as_deref());
        assert!(
            manifest.is_some_and(|path| path.ends_with("/.ctl/packslip.toml")),
            "{:?}",
            plan.packslip
        );
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("out");
        super::write_github_output(&plan, &out).unwrap();
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("version=1.2.3"), "{text}");
        assert!(text.contains("/.ctl/packslip.toml\n"), "{text}");
        assert!(text.contains("packslip-attest=true\n"), "{text}");
        let none = planned(
            &with(indoc::indoc! {"
                assets:
                  linux-x64: {}
            "})
            .unwrap(),
            "1.2.3",
        )
        .unwrap();
        assert_eq!(none.packslip, None);
    }

    #[test]
    fn a_packslip_path_starts_at_the_checkout_root() {
        let manifest = Path::new(".ctl/packslip.toml");
        assert_eq!(
            super::from_checkout(Path::new("."), manifest),
            ".ctl/packslip.toml"
        );
        assert_eq!(
            super::from_checkout(Path::new("tools/cli"), manifest),
            "tools/cli/.ctl/packslip.toml"
        );
    }

    #[test]
    fn a_packslip_without_a_target_fails_the_load() {
        let error = with(indoc::indoc! {"
            packslip: { manifest: .ctl/packslip.toml }
        "})
        .expect_err("no target");
        assert!(format!("{error:#}").contains("assets target"), "{error:#}");
    }

    fn recipe_of(config: &Config, id: &str) -> (Vec<String>, Vec<String>) {
        let plan = planned(config, "1.2.3").unwrap();
        let recipe = plan.recipes.get(id).unwrap().clone();
        (recipe.prepare, recipe.build)
    }

    #[test]
    fn a_target_prepare_and_build_beat_the_shared_ones() {
        let config = with(indoc::indoc! {"
            assets:
              prepare: [shared-prepare]
              build: [shared-build]
              linux-x64:
                prepare: [mise, run, musl, '{triple}']
                build: [mise, run, build, '{triple}']
              darwin-arm64: {}
        "})
        .unwrap();
        assert_eq!(
            recipe_of(&config, "linux-x64"),
            (
                strings(&["mise", "run", "musl", "{triple}"]),
                strings(&["mise", "run", "build", "{triple}"])
            )
        );
        assert_eq!(
            recipe_of(&config, "darwin-arm64"),
            (strings(&["shared-prepare"]), strings(&["shared-build"]))
        );
    }

    #[test]
    fn a_target_without_a_recipe_takes_the_shared_one_or_the_stock_one() {
        let shared = with(indoc::indoc! {"
            assets:
              build: [shared-build]
              linux-x64: {}
        "})
        .unwrap();
        assert_eq!(
            recipe_of(&shared, "linux-x64"),
            (Vec::new(), strings(&["shared-build"]))
        );
        let stock = with(indoc::indoc! {"
            assets:
              linux-x64: {}
        "})
        .unwrap();
        assert_eq!(
            recipe_of(&stock, "linux-x64"),
            (strings(STOCK_PREPARE), strings(STOCK_BUILD))
        );
    }

    #[test]
    fn a_target_build_drops_the_stock_prepare() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64:
                build: [own-build]
        "})
        .unwrap();
        assert_eq!(
            recipe_of(&config, "linux-x64"),
            (Vec::new(), strings(&["own-build"]))
        );
    }

    #[test]
    fn an_unknown_target_key_is_still_refused() {
        let error = with(indoc::indoc! {"
            assets:
              linux-x64:
                compile: [cargo]
        "})
        .expect_err("a typo'd recipe key must fail the load");
        assert!(format!("{error:#}").contains("compile"), "{error:#}");
    }

    /// A packslip with no manifest still signs: the plan names the mode and an
    /// empty manifest.
    #[test]
    fn a_packslip_without_a_manifest_still_names_its_mode() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64: {}
            packslip: { attest: link }
        "})
        .unwrap();
        let plan = planned(&config, "1.2.3").unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("out");
        super::write_github_output(&plan, &out).unwrap();
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("\npackslip=\n"), "{text}");
        assert!(text.contains("\npackslip-attest=link\n"), "{text}");
    }

    /// Each refusal names the entry's path and what is wrong with it.
    #[test]
    fn a_generated_path_that_leaves_the_tarball_fails_the_load() {
        for (path, said) in [
            ("../share/x.kdl", "has a .. component"),
            ("share/../../x", "has a .. component"),
            ("/etc/x", "is absolute"),
            ("-x/y.kdl", "starts with '-'"),
            ("share/--help", "starts with '-'"),
            ("share/", "ends in /"),
            ("", "is empty"),
            (".", "names the tarball's directory"),
            ("share\\x.kdl", "use only ASCII"),
            ("share/caf\u{e9}.kdl", "use only ASCII"),
            (
                "share/{version}.kdl",
                "not {bin}, {id}, {os}, {arch}, {triple}",
            ),
        ] {
            let error = with(&indoc::formatdoc! {r"
                assets:
                  generated:
                    - path: '{path}'
                      run: [spec]
                  linux-x64: {{}}
            "})
            .expect_err(path);
            let text = format!("{error:#}");
            assert!(text.contains("assets.generated[0].path"), "{path}: {text}");
            assert!(text.contains(said), "{path}: {text}");
        }
    }

    /// A path that equals, contains, or sits under another one, or replaces
    /// the binary, however it is spelled, fails the load.
    #[test]
    fn generated_paths_name_distinct_files() {
        for (paths, said) in [
            (
                &["share/a.kdl", "./share//a.kdl"][..],
                "assets.generated[0]",
            ),
            (&["share/a.kdl", "Share/A.kdl"][..], "assets.generated[0]"),
            (&["share", "share/a.kdl"][..], "assets.generated[0]"),
            (&["share/a.kdl", "share"][..], "assets.generated[0]"),
            (&["./demo"][..], "\"demo\""),
            (&["Demo"][..], "\"demo\""),
            (&["demo/x"][..], "\"demo\""),
        ] {
            let listed: String = paths
                .iter()
                .map(|path| {
                    indented(
                        &indoc::formatdoc! {"
                            - path: {path}
                              run: [spec]
                        "},
                        4,
                    )
                })
                .collect();
            let error = with(&indoc::formatdoc! {"
                assets:
                  bin: demo
                  generated:
                {listed}  linux-x64: {{}}
            "})
            .expect_err(&listed);
            let text = format!("{error:#}");
            assert!(text.contains(said), "{listed}: {text}");
            assert!(text.contains("target linux-x64"), "{listed}: {text}");
        }
    }

    /// A path with `{id}` names a file per target, so two targets that share
    /// a directory never meet, and a packed file elsewhere is no conflict.
    #[test]
    fn a_generated_path_is_checked_for_each_target() {
        let config = with(indoc::indoc! {"
            assets:
              bin: demo
              generated:
                - path: share/usage/{bin}.kdl
                  run: ['{binary}', --usage-spec]
                - path: share/{id}.txt
                  run: [spec]
              darwin-arm64: {}
              linux-x64: {}
        "})
        .unwrap();
        assert_eq!(config.assets.expect("assets").generated.len(), 2);
    }

    /// The files a target packs under `dir` count as packed, after the
    /// placeholders of that target expand.
    #[test]
    fn a_generated_path_may_not_replace_a_listed_file() {
        let error = with(indoc::indoc! {"
            assets:
              dir: out/{triple}
              files: [demo, LICENSE]
              generated:
                - path: license
                  run: [spec]
              linux-x64: {}
        "})
        .expect_err("license is LICENSE");
        let text = format!("{error:#}");
        assert!(text.contains("assets.generated[0].path"), "{text}");
        assert!(text.contains("\"LICENSE\""), "{text}");
    }
}
