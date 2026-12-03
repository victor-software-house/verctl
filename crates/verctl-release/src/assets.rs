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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use verctl_core::asset_rules::{components, expand_one};
use verctl_core::config::{AssetFormat, AssetTarget, Assets, Attest, Config, Generated};
use verctl_core::{process, runners};
use verctl_git as git;
use verctl_github as github;

use crate::{forge, release};

mod staging;
mod tarball;
mod zip;

/// Time limit for each build step of one target.
pub const BUILD_TIMEOUT: Duration = Duration::from_mins(15);

/// The signed packslip a Release carries when `.ctl/ver.yaml` sets `packslip`:
/// the file name `packslip` writes for a project at the root of its repository.
pub const BUNDLE: &str = "packslip.sigstore.json";

/// The Rust target triple this verctl was compiled for, which `build.rs`
/// reads from Cargo's `TARGET`. `release asset --prebuilt-self` packs the
/// running verctl only for a target of this triple.
pub const BUILD_TARGET: &str = env!("BUILD_TARGET");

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
    /// What each target's asset contains, by target id.
    #[serde(skip)]
    packs: BTreeMap<String, Pack>,
    /// The output format of each target, by target id.
    #[serde(skip)]
    formats: BTreeMap<String, AssetFormat>,
    /// Target ids built externally outside `verctl release asset`.
    #[serde(skip)]
    external: BTreeSet<String>,
    /// The files written from a command's output into every archive.
    #[serde(skip)]
    generated: Vec<Generated>,
}

impl AssetsPlan {
    /// Whether target `id` is built externally outside `verctl release asset`.
    #[must_use]
    pub fn is_external(&self, id: &str) -> bool {
        self.external.contains(id)
    }

    /// The output format declared for target `id`, or `None` when `id` is
    /// unknown.
    #[must_use]
    pub fn format_of(&self, id: &str) -> Option<AssetFormat> {
        self.formats.get(id).copied()
    }

    /// Display label for a target's `runs-on` column (`"external"` for
    /// external targets, otherwise the joined runner labels).
    #[must_use]
    pub fn runs_on(&self, row: &MatrixTarget) -> String {
        if self.is_external(&row.id) {
            "external".to_owned()
        } else {
            row.labels.join(", ")
        }
    }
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

/// What a target's asset contains, with placeholders still in it.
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
    /// One existing file staged as-is without archiving.
    Raw { file: String, key: String },
    /// Built by an external job outside `verctl release asset`.
    External,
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
    let mut formats = BTreeMap::new();
    let mut external = BTreeSet::new();
    for (id, spec) in &assets.targets {
        include.push(staging::resolve_target(config, id, spec, &bin, &version)?);
        packs.insert(id.clone(), pack(&assets, id, spec));
        recipes.insert(id.clone(), recipe(&assets, spec));
        formats.insert(id.clone(), spec.format);
        if spec.external {
            external.insert(id.clone());
        }
    }
    Ok(AssetsPlan {
        bin,
        version,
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
        formats,
        external,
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

/// What target `id` packs or stages: external, raw file, its own `files` under
/// `dir`, else the shared `files`, else the one `binary`.
fn pack(assets: &Assets, id: &str, spec: &AssetTarget) -> Pack {
    if spec.external {
        return Pack::External;
    }
    if spec.format == AssetFormat::Raw {
        let file = spec
            .file
            .as_ref()
            .map_or_default(|path| path.display().to_string());
        return Pack::Raw {
            file,
            key: format!("assets.{id}.file"),
        };
    }
    let Some(dir) = &assets.dir else {
        return Pack::Binary(
            assets
                .binary
                .clone()
                .unwrap_or_else(|| STOCK_BINARY.to_owned()),
        );
    };
    let (files, list) = spec.files.as_ref().map_or_else(
        || (&assets.files, "assets.files".to_owned()),
        |files| (files, format!("assets.{id}.files")),
    );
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
    let include: Vec<GithubRow> = plan
        .matrix
        .include
        .iter()
        .filter(|row| !plan.is_external(&row.id))
        .map(|row| GithubRow {
            id: row.id.clone(),
            labels: row.labels.clone(),
        })
        .collect();
    let has_assets = !include.is_empty();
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
    write_matrix_output(
        path,
        MatrixOutput {
            has_assets,
            tag: &plan.tag,
            include,
            extra: &extra,
        },
    )
}

struct MatrixOutput<'a> {
    has_assets: bool,
    tag: &'a str,
    include: Vec<GithubRow>,
    extra: &'a str,
}

/// One writer for both kinds of set, so a workflow reads `has_assets`, `tag`,
/// and `matrix` the same way from either.
fn write_matrix_output(path: &Path, output: MatrixOutput<'_>) -> Result<()> {
    use ctl_core::formatdoc;
    let MatrixOutput {
        has_assets,
        tag,
        include,
        extra,
    } = output;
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
    anyhow::ensure!(
        !plan.is_external(id),
        "target {id:?} is external; build it in its own job and pass it to `verctl release --assets-dir`"
    );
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
    let format = plan.formats.get(id).copied().unwrap_or_default();
    let artifact = root.join(&target.asset);
    if let Pack::Raw { file, key } = pack {
        anyhow::ensure!(
            prebuilt.is_none(),
            "target {id:?} uses format: raw and does not support --prebuilt-self"
        );
        let ctx = target_ctx(plan, target);
        run_recipe(plan, target, &ctx)?;
        let src = root.join(expand_one(file, &ctx));
        staging::stage_raw(root, &src, &artifact, key)?;
        return Ok(artifact);
    }
    let (dir, files, binary) = match prebuilt {
        Some(binary) => {
            let dir = staging::stage_prebuilt(plan, id, pack, binary, root)?;
            let staged = dir.join(&plan.bin);
            (dir, vec![plan.bin.clone()], staged)
        }
        None => compile(plan, target, pack, root)?,
    };
    let packed = generate(plan, target, &dir, &binary, files)
        .and_then(|files| pack_archive(format, &artifact, &dir, &files));
    if prebuilt.is_some() {
        let removed = fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()));
        packed?;
        removed?;
    } else {
        packed?;
    }
    Ok(artifact)
}

/// Writes `archive` from `dir` using the configured archive `format`.
fn pack_archive(format: AssetFormat, archive: &Path, dir: &Path, files: &[String]) -> Result<()> {
    match format {
        AssetFormat::TarGz => {
            tarball::write_tar_gz(archive, dir, files, tarball::SymlinkPolicy::Reject)
        }
        AssetFormat::Zip => zip::write_zip(archive, dir, files),
        AssetFormat::Raw => bail!("raw format does not pack an archive"),
    }
}

/// Runs the target's `prepare` and `build` commands.
fn run_recipe(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    ctx: &BTreeMap<&str, String>,
) -> Result<()> {
    let recipe = plan
        .recipes
        .get(&target.id)
        .with_context(|| format!("target {:?} is not in assets", target.id))?;
    if !recipe.prepare.is_empty() {
        let prepare = expand(&recipe.prepare, ctx);
        process::run_inherit(&prepare, BUILD_TIMEOUT).context("assets.prepare")?;
    }
    let build = expand(&recipe.build, ctx);
    process::run_inherit(&build, BUILD_TIMEOUT).context("assets.build")?;
    Ok(())
}

/// Runs the target's `prepare` and `build`, then returns the directory its
/// archive is cut from, the entries it contains, and the binary the build made.
/// A target that packs `files` under `dir` has the binary at `dir/{bin}`.
fn compile(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    pack: &Pack,
    root: &Path,
) -> Result<(PathBuf, Vec<String>, PathBuf)> {
    let ctx = target_ctx(plan, target);
    run_recipe(plan, target, &ctx)?;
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
        Pack::Raw { file: _, key: _ } | Pack::External => {
            bail!("target {:?} does not compile an archive pack", target.id)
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
        staging::write_new_file(dir, &relative, &content)
            .with_context(|| format!("assets.generated {relative}"))?;
        files.push(relative);
    }
    Ok(files)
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
    write_matrix_output(
        path,
        MatrixOutput {
            has_assets: !plan.targets.is_empty(),
            tag: &plan.tag,
            include,
            extra: "",
        },
    )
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
    tarball::write_tar_gz(
        &archive,
        &dir,
        &files,
        tarball::SymlinkPolicy::PreserveRelativeInRoot,
    )?;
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
    let repo = forge::repo(root)?;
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

#[cfg(test)]
mod tests;
