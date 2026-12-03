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
        .and_then(|files| pack_archive(format, &artifact, &dir, files));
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
fn pack_archive(format: AssetFormat, archive: &Path, dir: &Path, files: Vec<String>) -> Result<()> {
    match format {
        AssetFormat::TarGz => tar(archive, dir, files),
        AssetFormat::Zip => zip::write_zip(archive, dir, &files),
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
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::{env, fs};

    use anyhow::Result;
    use verctl_core::config::Config;

    use super::{STOCK_BUILD, STOCK_PREPARE, plan, strings};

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
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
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
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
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
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        assert!(text.contains("\npackslip=\n"), "{text}");
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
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

    #[test]
    fn raw_target_stages_file_without_tar_and_keeps_in_place_file_intact() {
        let config = with(indoc::indoc! {r#"
            assets:
              macos-pkg:
                runner: big
                format: raw
                build: ["true"]
                file: build/App.pkg
        "#})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "1.2.3");
        fs::create_dir_all(root.path().join("build")).unwrap();
        fs::write(root.path().join("build/App.pkg"), b"pkg-payload").unwrap();

        let planned = plan(&config, root.path()).unwrap();
        let staged = super::build(&planned, "macos-pkg", root.path(), None).unwrap();
        assert_eq!(staged, root.path().join("App.pkg"));
        assert_eq!(fs::read(&staged).unwrap(), b"pkg-payload");

        let in_place = with(indoc::indoc! {r#"
            assets:
              macos-pkg:
                runner: big
                format: raw
                build: ["true"]
                file: App.pkg
        "#})
        .unwrap();
        let in_place_plan = plan(&in_place, root.path()).unwrap();
        let kept = super::build(&in_place_plan, "macos-pkg", root.path(), None).unwrap();
        assert_eq!(kept, root.path().join("App.pkg"));
        assert_eq!(fs::read(&kept).unwrap(), b"pkg-payload");
    }

    #[test]
    fn raw_target_rejects_missing_file_and_source_or_destination_symlinks() {
        let config = with(indoc::indoc! {r#"
            assets:
              macos-pkg:
                runner: big
                format: raw
                build: ["true"]
                file: build/App.pkg
        "#})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "1.2.3");
        let planned = plan(&config, root.path()).unwrap();

        let missing = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
        let missing_text = format!("{missing:#}");
        assert!(
            missing_text.contains("assets.macos-pkg.file"),
            "{missing_text}"
        );
        assert!(missing_text.contains("App.pkg"), "{missing_text}");

        let outside = tempfile::TempDir::new().unwrap();
        let secret = outside.path().join("secret.pkg");
        fs::write(&secret, b"outside").unwrap();
        fs::create_dir_all(root.path().join("build")).unwrap();
        symlink(&secret, root.path().join("build/App.pkg")).unwrap();

        let src_link = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
        let src_text = format!("{src_link:#}");
        assert!(src_text.contains("symlink"), "{src_text}");

        fs::remove_file(root.path().join("build/App.pkg")).unwrap();
        fs::write(root.path().join("build/App.pkg"), b"legit").unwrap();
        symlink(&secret, root.path().join("App.pkg")).unwrap();

        let dest_link = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
        let dest_text = format!("{dest_link:#}");
        assert!(dest_text.contains("symlink"), "{dest_text}");
        assert_eq!(fs::read(&secret).unwrap(), b"outside");
    }

    #[test]
    fn zip_target_packs_zip_archive_with_executable_bits() {
        let config = with(indoc::indoc! {r#"
            assets:
              build: ["true"]
              binary: out/{bin}
              darwin-arm64:
                format: zip
        "#})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "1.2.3");
        let out = root.path().join("out");
        fs::create_dir_all(&out).unwrap();
        let bin = out.join("verctl");
        fs::write(
            &bin,
            indoc::indoc! {"
                #!/bin/sh
                echo zip
            "},
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let planned = plan(&config, root.path()).unwrap();
        let archive = super::build(&planned, "darwin-arm64", root.path(), None).unwrap();
        assert_eq!(archive, root.path().join("verctl_1.2.3_macos_arm64.zip"));
        let bytes = fs::read(&archive).unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
    }

    #[test]
    fn external_target_omits_matrix_row_and_refuses_release_asset_build() {
        let config = with(indoc::indoc! {"
            assets:
              linux-x64: {}
              macos-pkg:
                format: raw
                external: true
                name: App.pkg
        "})
        .unwrap();
        let root = tempfile::TempDir::new().unwrap();
        write_cargo(root.path(), "1.2.3");
        let planned = plan(&config, root.path()).unwrap();
        assert!(planned.is_external("macos-pkg"));
        assert!(!planned.is_external("linux-x64"));

        let out = root.path().join("out");
        super::write_github_output(&planned, &out).unwrap();
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("has_assets=true\n"), "{text}");
        assert!(text.contains("\"linux-x64\""), "{text}");
        assert!(!text.contains("\"macos-pkg\""), "{text}");

        let external_only = with(indoc::indoc! {"
            assets:
              macos-pkg:
                format: raw
                external: true
                name: App.pkg
        "})
        .unwrap();
        let ext_plan = plan(&external_only, root.path()).unwrap();
        let ext_out = root.path().join("ext-out");
        super::write_github_output(&ext_plan, &ext_out).unwrap();
        let ext_text = fs::read_to_string(&ext_out).unwrap();
        assert!(ext_text.contains("has_assets=false\n"), "{ext_text}");
        assert!(ext_text.contains("matrix={\"include\":[]}\n"), "{ext_text}");

        let err = super::build(&planned, "macos-pkg", root.path(), None).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("external"), "{msg}");
        assert!(msg.contains("--assets-dir"), "{msg}");
    }
}
