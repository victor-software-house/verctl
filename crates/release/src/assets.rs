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
use verctl_core::config::{
    AssetFormat, AssetTarget, Assets, Attest, Config, Generated, MacosPackage, MacosSigning,
};
use verctl_core::{process, runners};
use verctl_git as git;

mod github_output;
mod macos_signing;
mod staging;
mod tarball;
mod vendored;
mod zip;

pub use github_output::write_github_output;
use github_output::{GithubRow, MatrixOutput, write_matrix_output};
#[cfg(test)]
use vendored::checksum_line;
pub use vendored::{
    VendoredPlan, VendoredTarget, VendoredUpload, build_vendored, plan_vendored, upload_vendored,
    write_vendored_github_output,
};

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
    /// macOS signing mode declared for each target, by target id.
    #[serde(skip)]
    macos_signing: BTreeMap<String, MacosSigning>,
    /// Optional `Info.plist` path declared for each target, by target id.
    #[serde(skip)]
    info_plists: BTreeMap<String, PathBuf>,
    /// Optional custom `sign` argv declared for each target, by target id.
    #[serde(skip)]
    signs: BTreeMap<String, Vec<String>>,
    /// Declarative macOS Tier 2/3 packaging specs, by target id.
    #[serde(skip)]
    macos_packages: BTreeMap<String, MacosPackage>,
    /// All resolved uploaded asset filenames for each target, by target id.
    #[serde(skip)]
    outputs: BTreeMap<String, Vec<String>>,
    /// Effective build provenance attestation mode (`packslip.attest` or
    /// standalone `assets.attest`).
    #[serde(skip)]
    attest: Option<Attest>,
    /// Primary Cargo package name (first entry in `packages`), used to pass
    /// `-p <package>` when stock Cargo builds run `cargo rustc` for
    /// `info_plist`.
    #[serde(skip)]
    package: String,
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

    /// The macOS signing mode declared for target `id`, defaulting to
    /// [`MacosSigning::None`].
    #[must_use]
    pub fn macos_signing_of(&self, id: &str) -> MacosSigning {
        self.macos_signing
            .get(id)
            .copied()
            .unwrap_or(MacosSigning::None)
    }

    /// All resolved uploaded asset file names for target `id`.
    #[must_use]
    pub fn outputs_of(&self, id: &str) -> &[String] {
        self.outputs.get(id).map_or(&[], Vec::as_slice)
    }

    /// Declarative macOS packaging specification for target `id`, if
    /// configured.
    #[must_use]
    pub fn macos_package_of(&self, id: &str) -> Option<&MacosPackage> {
        self.macos_packages.get(id)
    }

    /// Effective build provenance attestation mode for declared release
    /// assets, resolved from `packslip.attest` or standalone `assets.attest`.
    #[must_use]
    pub const fn attest_mode(&self) -> Option<Attest> {
        self.attest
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
    custom_build: bool,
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
    /// One or more existing files staged as-is without archiving.
    Raw { outputs: Vec<RawStaged> },
    /// Built by an external job outside `verctl release asset`.
    External,
}

/// One raw file staged from a single `format: raw` target build.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RawStaged {
    file: String,
    asset: String,
    key: String,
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
    let workdir = git::workdir_covering(root);
    let tag = config
        .tags
        .render_for_package_in(&version, package, root, workdir.as_deref())?;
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
    let mut macos_signing = BTreeMap::new();
    let mut info_plists = BTreeMap::new();
    let mut signs = BTreeMap::new();
    let mut macos_packages = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    for (id, spec) in &assets.targets {
        let (target, resolved_outputs) = staging::resolve_target(config, id, spec, &bin, &version)?;
        packs.insert(id.clone(), pack(&assets, id, spec, &resolved_outputs));
        include.push(target);
        outputs.insert(id.clone(), resolved_outputs);
        recipes.insert(id.clone(), recipe(&assets, spec));
        formats.insert(id.clone(), spec.format);
        macos_signing.insert(id.clone(), spec.macos_signing);
        if let Some(plist) = &spec.info_plist {
            info_plists.insert(id.clone(), plist.clone());
        }
        if let Some(sign) = &spec.sign {
            signs.insert(id.clone(), sign.clone());
        }
        if let Some(macos) = &spec.macos {
            macos_packages.insert(id.clone(), macos.clone());
        }
        if spec.external {
            external.insert(id.clone());
        }
    }
    let attest = config
        .packslip
        .as_ref()
        .map(|packslip| packslip.attest)
        .or(assets.attest);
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
        macos_signing,
        info_plists,
        signs,
        macos_packages,
        outputs,
        attest,
        package: package.name.clone(),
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
        .unwrap_or_else(
            || {
                if custom_build { Vec::new() } else { strings(STOCK_PREPARE) }
            },
        );
    let build = spec
        .build
        .clone()
        .or_else(|| assets.build.clone())
        .unwrap_or_else(|| strings(STOCK_BUILD));
    Recipe {
        prepare,
        build,
        custom_build,
    }
}

/// What target `id` packs or stages: external, raw file(s), its own `files`
/// under `dir`, else the shared `files`, else the one `binary`.
fn pack(assets: &Assets, id: &str, spec: &AssetTarget, resolved_outputs: &[String]) -> Pack {
    if spec.external {
        return Pack::External;
    }
    if spec.format == AssetFormat::Raw {
        if let Some(outputs) = &spec.outputs {
            let staged = outputs
                .iter()
                .enumerate()
                .zip(resolved_outputs.iter())
                .map(|((index, output), asset)| RawStaged {
                    file: output.file.display().to_string(),
                    asset: asset.clone(),
                    key: format!("assets.{id}.outputs[{index}].file"),
                })
                .collect();
            return Pack::Raw { outputs: staged };
        }
        if spec.macos.is_some() {
            let staged = resolved_outputs
                .iter()
                .map(|asset| RawStaged {
                    file: asset.clone(),
                    asset: asset.clone(),
                    key: format!("assets.{id}.macos"),
                })
                .collect();
            return Pack::Raw { outputs: staged };
        }
        let file = spec
            .file
            .as_ref()
            .map_or_default(|path| path.display().to_string());
        let asset = resolved_outputs.first().cloned().unwrap_or_default();
        return Pack::Raw {
            outputs: vec![RawStaged {
                file,
                asset,
                key: format!("assets.{id}.file"),
            }],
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
    build_all(plan, id, root, prebuilt)?
        .into_iter()
        .next()
        .with_context(|| format!("target {id:?} staged no output files"))
}

/// Builds target `id` and writes all staged artifacts to `root`.
///
/// Archive and single-file `raw` targets return one path. Multi-file `raw`
/// targets run `prepare` and `build` once and stage every declared output.
///
/// # Errors
///
/// Returns an error under the same conditions as [`build`].
pub fn build_all(
    plan: &AssetsPlan,
    id: &str,
    root: &Path,
    prebuilt: Option<&Path>,
) -> Result<Vec<PathBuf>> {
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
    if let Pack::Raw { outputs } = pack {
        anyhow::ensure!(
            prebuilt.is_none(),
            "target {id:?} uses format: raw and does not support --prebuilt-self"
        );
        let ctx = target_ctx(plan, target);
        run_recipe(plan, target, root, &ctx)?;
        let signing = plan.macos_signing_of(id).is_enabled();
        let sign_override = plan.signs.get(id).map(Vec::as_slice);
        let mut staged = Vec::with_capacity(outputs.len());
        for entry in outputs {
            let src = root.join(expand_one(&entry.file, &ctx));
            if signing {
                macos_signing::sign_and_verify_raw(&src, sign_override, &ctx)?;
            }
            let dest = root.join(&entry.asset);
            staging::stage_raw(root, &src, &dest, &entry.key)?;
            staged.push(dest);
        }
        return Ok(staged);
    }
    let (dir, files, binary) = match prebuilt {
        Some(binary) => {
            let dir = staging::stage_prebuilt(plan, id, pack, binary, root)?;
            let staged = dir.join(&plan.bin);
            (dir, vec![plan.bin.clone()], staged)
        }
        None => compile(plan, target, pack, root)?,
    };
    let packed = sign_archive_if_enabled(plan, target, &dir, &files, &binary)
        .and_then(|()| generate(plan, target, &dir, &binary, files))
        .and_then(|files| pack_archive(format, &artifact, &dir, &files));
    if prebuilt.is_some() {
        let removed = fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()));
        packed?;
        removed?;
    } else {
        packed?;
    }
    Ok(vec![artifact])
}

fn sign_archive_if_enabled(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    dir: &Path,
    files: &[String],
    binary: &Path,
) -> Result<()> {
    if !plan.macos_signing_of(&target.id).is_enabled() {
        return Ok(());
    }
    let binaries = if matches!(
        plan.packs.get(&target.id),
        Some(Pack::Files {
            dir: _,
            files: _,
            list: _
        })
    ) {
        macos_signing::collect_executables(dir, files)?
    } else {
        vec![binary.to_path_buf()]
    };
    let ctx = target_ctx(plan, target);
    macos_signing::sign_and_notarize_archive(
        &binaries,
        plan.signs.get(&target.id).map(Vec::as_slice),
        &ctx,
    )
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
    root: &Path,
    ctx: &BTreeMap<&str, String>,
) -> Result<()> {
    let recipe = plan
        .recipes
        .get(&target.id)
        .with_context(|| format!("target {:?} is not in assets", target.id))?;
    let mut ctx = ctx.clone();
    let info_plist = match plan.info_plists.get(&target.id) {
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
        process::run_inherit(&prepare, BUILD_TIMEOUT).context("assets.prepare")?;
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
            process::run_inherit(&stock, BUILD_TIMEOUT).context("assets.build")?;
        }
        let build = macos_signing::cargo_rustc_info_plist_argv(
            &plan.package,
            &target.triple,
            &plan.bin,
            abs_plist,
        )?;
        process::run_inherit(&build, BUILD_TIMEOUT).context("assets.build")?;
    } else {
        let build = expand(&recipe.build, &ctx);
        process::run_inherit(&build, BUILD_TIMEOUT).context("assets.build")?;
    }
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
    run_recipe(plan, target, root, &ctx)?;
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
        Pack::Raw { outputs: _ } | Pack::External => {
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

pub(super) fn expand(parts: &[String], ctx: &BTreeMap<&str, String>) -> Vec<String> {
    parts.iter().map(|part| expand_one(part, ctx)).collect()
}

#[cfg(test)]
mod tests;
