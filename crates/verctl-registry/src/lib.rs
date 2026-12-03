//! Whether a registry already lists a package version.
//!
//! `release` checks the registry before it runs a publisher, so a rerun after
//! a partial failure skips the upload. It checks again afterwards, so a
//! publisher that exits zero without publishing fails the run.
//!
//! A cargo package that the stock publisher sends to crates.io is read from
//! the crates.io sparse index. Any other package is checked through its
//! recipe's `query`, or has no check and keeps the stderr match.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fmt, fs, thread};

use anyhow::{Context, Result, bail, ensure};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use semver::Version;
use tokio::runtime::Builder;
use toml_edit::{DocumentMut, Item};
use verctl_core::repo::Repo;
use verctl_core::{http_date, lookup, process};

/// Automated contract check against crates.io's OpenAPI 3.1 schema.
pub mod openapi_contract;
/// Direct crates.io package upload (`PUT <api>/crates/new`) via `crates-io`
/// and `reqwest`.
pub mod publish;
mod trustpub_only;

use trustpub_only::{ConfigPages, FirstPageBadRequest};
pub use trustpub_only::{
    PublishAccess, TrustpubOnlyOutcome, crates_io_delete_github_configs_for_workflow,
    crates_io_set_trustpub_only, crates_io_trustpub_only,
};

/// The root URL of the crates.io sparse index.
///
/// The index is public and needs no auth. It is the listing Cargo itself
/// trusts for crates.io, as the [sparse protocol] documents.
///
/// [sparse protocol]: https://doc.rust-lang.org/cargo/reference/registry-index.html#sparse-protocol
pub const CRATES_IO_INDEX: &str = "https://index.crates.io";

/// The root URL of the crates.io API, which [`crates_io_user_owners`],
/// [`crates_io_newest_trust`], and [`crates_io_github_configs`] read.
pub const CRATES_IO_API: &str = "https://crates.io/api/v1";

/// The crates.io a run reads, and the owner's token its `trust` proof sends
/// there.
///
/// `release --crates-io-index` and `--crates-io-api` set the two addresses,
/// so a run can read crates.io's staging instance, or a test a recorded one.
///
/// Its `Debug` output shows whether the token is set and hides it, so an
/// error or a log line that prints it contains no secret.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CratesIo<'a> {
    /// The sparse index root, such as [`CRATES_IO_INDEX`], which the
    /// completeness check and the check after each upload read.
    pub index: &'a str,
    /// The API root, such as [`CRATES_IO_API`], which the release proof reads.
    pub api: &'a str,
    /// An owner's token for the `trust` proof, from
    /// [`verctl_core::registry_token::OWNER`], or `None` to skip it.
    pub owner_token: Option<&'a str>,
}

impl CratesIo<'static> {
    /// crates.io itself, with no owner's token.
    pub const PUBLIC: Self = Self {
        index: CRATES_IO_INDEX,
        api: CRATES_IO_API,
        owner_token: None,
    };
}

impl fmt::Debug for CratesIo<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CratesIo")
            .field("index", &self.index)
            .field("api", &self.api)
            .field("owner_token", &self.owner_token.map(|_| "<redacted>"))
            .finish()
    }
}

/// The registry name Cargo gives crates.io, in `publish`, `--registry`, and
/// `registry.default`.
const CRATES_IO: &str = "crates-io";

/// How long one `query` command may run.
const QUERY_TIMEOUT: Duration = Duration::from_mins(1);

/// How long one sparse index request may take.
const INDEX_TIMEOUT: Duration = Duration::from_secs(30);

/// How long to wait between the checks after a publish. The crates.io index
/// and npm-compatible metadata can trail a successful upload by tens of
/// seconds. One check right after the publisher exits would then fail a good
/// release.
///
/// The total stays near two minutes, short enough that a publisher which
/// exited zero without publishing still fails the job promptly.
pub const LISTING_DELAYS: [Duration; 6] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

/// How `release` decides whether a package version is already published.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// Read the crate's file in the crates.io sparse index.
    CratesIo {
        /// The crate name as the manifest spells it.
        name: String,
    },
    /// Run this argv in `dir`; it exits zero and prints the version when the
    /// registry has it.
    Query {
        /// The expanded command.
        argv: Vec<String>,
        /// The package directory, where the publisher's registry config
        /// (`bunfig.toml`, `.npmrc`) is in effect.
        dir: PathBuf,
    },
    /// No registry check: the publish succeeds on a zero exit, or on stderr
    /// saying the version already exists.
    Unchecked,
}

impl Check {
    /// Whether the registry lists `version` right now.
    ///
    /// # Errors
    ///
    /// Returns an error when:
    ///
    /// - the crates.io index answers with a status other than 200 or 404;
    /// - the crates.io index answers with a line that is not a JSON version
    ///   record;
    /// - a `query` cannot be started or times out.
    ///
    /// A `query` that exits non-zero gives an answer instead of an error: the
    /// version is not listed.
    ///
    /// Only a registry that gave no answer is a [`lookup::Unavailable`]. That
    /// covers an index request that could not connect or timed out, an index
    /// 5xx, and a `query` that timed out. A line that does not parse and a
    /// `query` that cannot be started stay errors.
    ///
    /// A crate is read from the sparse index at `index`, such as
    /// [`CRATES_IO_INDEX`].
    ///
    /// A `query` runs with `env` set. `release` passes the registry token
    /// under the variable its publisher reads, because a query against a
    /// private registry needs the same credential. A check that publishes
    /// nothing passes none.
    pub fn lists(&self, index: &str, version: &str, env: &[(&str, &str)]) -> Result<bool> {
        match self {
            Self::CratesIo { name } => crates_io_lists(index, name, version),
            Self::Query { argv, dir } => query_lists(argv, dir, version, env),
            Self::Unchecked => Ok(false),
        }
    }
}

/// Where a cargo package publishes, as far as verctl can tell.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CargoTarget {
    /// Every place Cargo reads the target names crates.io.
    CratesIo,
    /// Some place names another registry, or forbids publishing.
    Other,
    /// A file Cargo would read cannot be parsed, uses `include`, or defers to
    /// the workspace, so the target cannot be known without Cargo.
    Unknown,
}

/// The environment Cargo resolves `registry.default` from, passed in so a test
/// can plant it: `std::env::set_var` is `unsafe`, which this crate denies.
#[derive(Debug, Clone, Default)]
pub struct CargoEnv {
    /// `CARGO_REGISTRY_DEFAULT`.
    pub registry_default: Option<String>,
    /// `CARGO_HOME`, or `~/.cargo` when unset.
    pub cargo_home: Option<PathBuf>,
}

impl CargoEnv {
    /// Read `CARGO_REGISTRY_DEFAULT`, `CARGO_HOME`, and `HOME` from the
    /// process. An empty value counts as unset.
    #[must_use]
    pub fn from_env() -> Self {
        let non_empty = |key: &str| env::var_os(key).filter(|value| !value.is_empty());
        Self {
            registry_default: non_empty("CARGO_REGISTRY_DEFAULT")
                .map(|value| value.to_string_lossy().into_owned()),
            cargo_home: non_empty("CARGO_HOME")
                .map(PathBuf::from)
                .or_else(|| non_empty("HOME").map(|home| PathBuf::from(home).join(".cargo"))),
        }
    }
}

/// Where the stock cargo publisher would publish the package in `manifest`.
///
/// It is crates.io only when all of these apply:
///
/// - the package's `registry` in `.ctl/ver.yaml` is unset, empty, or
///   `crates-io`;
/// - the manifest's `publish` is absent, `true`, or names only `crates-io`;
/// - the `registry.default` Cargo resolves for `cwd` is unset or `crates-io`.
///
/// The stock publisher runs from the repository root with `--manifest-path`,
/// so `cwd` is that root instead of the package directory.
///
/// `registry.default` resolves in Cargo's documented order. The first source
/// that sets it wins:
///
/// 1. `CARGO_REGISTRY_DEFAULT`;
/// 2. `.cargo/config.toml` in `cwd` and each parent up to the filesystem root;
/// 3. the config in `CARGO_HOME`.
///
/// A directory with both `config` and `config.toml` is read from
/// the extensionless file, as Cargo does ([hierarchical structure]).
///
/// # Errors
///
/// Returns an error when the manifest cannot be read.
///
/// [hierarchical structure]: https://doc.rust-lang.org/cargo/reference/config.html#hierarchical-structure
pub fn cargo_target(
    package_registry: Option<&str>,
    manifest: &Path,
    cwd: &Path,
    env: &CargoEnv,
) -> Result<CargoTarget> {
    if package_registry.is_some_and(|registry| !registry.is_empty() && registry != CRATES_IO) {
        return Ok(CargoTarget::Other);
    }
    let raw = fs::read_to_string(manifest).with_context(|| manifest.display().to_string())?;
    let Ok(document) = raw.parse::<DocumentMut>() else {
        return Ok(CargoTarget::Unknown);
    };
    Ok(with_default(manifest_publish(&document), cwd, env))
}

/// Where the stock cargo publisher would publish a workspace member, from the
/// `publish` list `cargo metadata` resolves for it: `None` when the member
/// names no registry, which allows any.
///
/// It follows [`cargo_target`]. The result is crates.io only when all of
/// these apply:
///
/// - the package's `registry` is unset, empty, or `crates-io`;
/// - the list is absent or names only `crates-io`;
/// - the `registry.default` Cargo resolves for `cwd` is unset or `crates-io`.
#[must_use]
pub fn cargo_member_target(
    package_registry: Option<&str>,
    publish: Option<&[String]>,
    cwd: &Path,
    env: &CargoEnv,
) -> CargoTarget {
    if package_registry.is_some_and(|registry| !registry.is_empty() && registry != CRATES_IO) {
        return CargoTarget::Other;
    }
    let listed = match publish {
        None => CargoTarget::CratesIo,
        Some([only]) if only == CRATES_IO => CargoTarget::CratesIo,
        Some(_) => CargoTarget::Other,
    };
    with_default(listed, cwd, env)
}

/// `manifest`, the target the manifest's own `publish` allows, narrowed by the
/// `registry.default` Cargo resolves for `cwd`.
fn with_default(manifest: CargoTarget, cwd: &Path, env: &CargoEnv) -> CargoTarget {
    match manifest {
        CargoTarget::CratesIo => {}
        other @ (CargoTarget::Other | CargoTarget::Unknown) => return other,
    }
    match registry_default(cwd, env) {
        DefaultRegistry::Unset => CargoTarget::CratesIo,
        DefaultRegistry::Named(name) if name == CRATES_IO => CargoTarget::CratesIo,
        DefaultRegistry::Named(_) => CargoTarget::Other,
        DefaultRegistry::Unknown => CargoTarget::Unknown,
    }
}

/// What the manifest's `package.publish` specifies.
fn manifest_publish(document: &DocumentMut) -> CargoTarget {
    let Some(publish) = document
        .get("package")
        .and_then(|package| package.get("publish"))
    else {
        return CargoTarget::CratesIo;
    };
    if let Some(allowed) = publish.as_bool() {
        return if allowed {
            CargoTarget::CratesIo
        } else {
            CargoTarget::Other
        };
    }
    if let Some(registries) = publish.as_array() {
        let names: Vec<Option<&str>> = registries.iter().map(|name| name.as_str()).collect();
        return if names == [Some(CRATES_IO)] {
            CargoTarget::CratesIo
        } else {
            CargoTarget::Other
        };
    }
    CargoTarget::Unknown
}

/// The `registry.default` Cargo resolves.
#[derive(Debug, PartialEq, Eq)]
enum DefaultRegistry {
    Unset,
    Named(String),
    Unknown,
}

fn registry_default(cwd: &Path, env: &CargoEnv) -> DefaultRegistry {
    if let Some(name) = &env.registry_default {
        return DefaultRegistry::Named(name.clone());
    }
    let dirs = cwd.ancestors().map(|dir| dir.join(".cargo"));
    for dir in dirs.chain(env.cargo_home.iter().cloned()) {
        match config_default(&dir) {
            DefaultRegistry::Unset => {}
            found @ (DefaultRegistry::Named(_) | DefaultRegistry::Unknown) => return found,
        }
    }
    DefaultRegistry::Unset
}

/// `registry.default` from the config file in one Cargo config directory.
fn config_default(dir: &Path) -> DefaultRegistry {
    let Some(path) = ["config", "config.toml"]
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
    else {
        return DefaultRegistry::Unset;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return DefaultRegistry::Unknown;
    };
    let Ok(document) = raw.parse::<DocumentMut>() else {
        return DefaultRegistry::Unknown;
    };
    if document.contains_key("include") {
        return DefaultRegistry::Unknown;
    }
    match document
        .get("registry")
        .and_then(|registry| registry.get("default"))
    {
        None => DefaultRegistry::Unset,
        Some(Item::Value(value)) => value.as_str().map_or(DefaultRegistry::Unknown, |name| {
            DefaultRegistry::Named(name.to_owned())
        }),
        Some(_) => DefaultRegistry::Unknown,
    }
}

/// The index file for `name`, under the layout Cargo documents: one, two, and
/// three character names live in `1/`, `2/`, and `3/<first char>/`, and
/// longer ones in `<first two>/<next two>/`, all lowercased.
fn index_path(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

/// The file of `name` in the crates.io index under `base`, or `None` when the
/// index has none.
///
/// # Errors
///
/// Returns an error when `name` is not ASCII, the request fails, or the index
/// answers with a status other than 200 or 404.
fn index_file(base: &str, name: &str) -> Result<Option<String>> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!("{}/{}", base.trim_end_matches('/'), index_path(name));
    block(fetch(&url, None))
}

/// What the crates.io index shows of one version of a crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStatus {
    /// The index has no file for the crate, so no version of it was published.
    NoCrate,
    /// The index has the crate and not this version.
    Unlisted,
    /// The index lists the version.
    Listed,
}

/// What the crates.io index under `base` shows of `version` of `name`, from
/// one read of the crate's file.
///
/// A version matches when it has the same semver precedence, so build
/// metadata never makes a published version look absent.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - `version` is not semver;
/// - the request fails;
/// - the index answers with a status other than 200 or 404;
/// - a line in the crate's file is not a JSON version record.
pub fn crates_io_listing(base: &str, name: &str, version: &str) -> Result<IndexStatus> {
    let wanted = Version::parse(version).with_context(|| format!("semver {version:?}"))?;
    let Some(body) = index_file(base, name)? else {
        return Ok(IndexStatus::NoCrate);
    };
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let record: IndexRecord = serde_json::from_str(line)
            .with_context(|| format!("crates.io index line for {name}"))?;
        if Version::parse(&record.vers)
            .is_ok_and(|vers| vers.cmp_precedence(&wanted) == Ordering::Equal)
        {
            return Ok(IndexStatus::Listed);
        }
    }
    Ok(IndexStatus::Unlisted)
}

/// Whether the crates.io index under `base` lists `version` of `name`, as
/// [`crates_io_listing`] reads it.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates_io_listing`].
pub fn crates_io_lists(base: &str, name: &str, version: &str) -> Result<bool> {
    Ok(crates_io_listing(base, name, version)? == IndexStatus::Listed)
}

/// The release cargo-semver-checks compares `current` of `name` against.
/// It is the highest version that the crates.io index under `base` lists, is
/// at most `current`, and is neither a pre-release nor yanked. Otherwise it is
/// the highest version at most `current`. `None` when the index has no such
/// version.
///
/// This is cargo-semver-checks 0.51.0's own choice (`choose_baseline_version`
/// in `src/rustdoc_gen.rs`), so a decision made from it applies to the
/// baseline the check reads.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates_io_lists`].
pub fn crates_io_baseline(base: &str, name: &str, current: &Version) -> Result<Option<Version>> {
    let Some(body) = index_file(base, name)? else {
        return Ok(None);
    };
    let mut released = Vec::new();
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let record: IndexRecord = serde_json::from_str(line)
            .with_context(|| format!("crates.io index line for {name}"))?;
        if let Ok(vers) = Version::parse(&record.vers)
            && vers <= *current
        {
            released.push((vers, record.yanked));
        }
    }
    released.sort();
    let stable = released
        .iter()
        .rev()
        .find(|(vers, yanked)| vers.pre.is_empty() && !yanked);
    Ok(stable.or(released.last()).map(|(vers, _)| vers.clone()))
}

/// The logins of the user owners of `name`, from the crates.io API under
/// `base`, which needs no token. A team owner has a login too, and is left
/// out. `None` when crates.io does not know the crate.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - the request fails;
/// - the API answers with a status other than 200 or 404;
/// - the body is not the owners JSON.
///
/// Only an API that gave no answer is a [`lookup::Unavailable`], under the
/// conditions of [`Check::lists`].
pub fn crates_io_user_owners(base: &str, name: &str) -> Result<Option<Vec<String>>> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!("{}/crates/{name}/owners", base.trim_end_matches('/'));
    let Some(body) = block(fetch(&url, None))? else {
        return Ok(None);
    };
    let owners: Owners =
        serde_json::from_str(&body).with_context(|| format!("crates.io owners of {name}"))?;
    Ok(Some(
        owners
            .users
            .into_iter()
            .filter(|owner| owner.kind == "user")
            .map(|owner| owner.login)
            .collect(),
    ))
}

/// How a crate's newest version reached crates.io, as its `trustpub_data`
/// records it.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedUpload {
    /// Trusted publishing from a GitHub Actions run.
    GitHub {
        /// The `owner/name` of the repository whose workflow published it.
        repository: String,
    },
    /// Trusted publishing from a GitLab CI pipeline.
    GitLab {
        /// The `group/project` path of the project that published it.
        project_path: String,
    },
    /// Not through trusted publishing: a token upload, or no version at all.
    Untrusted,
}

/// How the newest version of `name` reached crates.io, from the crates.io
/// API under `base`, which needs no token. The newest is the first version
/// `sort=date` lists. A crate crates.io does not know, or one with no
/// version, is [`TrustedUpload::Untrusted`].
///
/// # Errors
///
/// Returns an error under the conditions of [`crates_io_user_owners`], or
/// when `trustpub_data` names a provider other than `github` or `gitlab`.
pub fn crates_io_newest_trust(base: &str, name: &str) -> Result<TrustedUpload> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!(
        "{}/crates/{name}/versions?per_page=1&sort=date",
        base.trim_end_matches('/')
    );
    let Some(body) = block(fetch(&url, None))? else {
        return Ok(TrustedUpload::Untrusted);
    };
    let listed: Versions =
        serde_json::from_str(&body).with_context(|| format!("crates.io versions of {name}"))?;
    match listed
        .versions
        .into_iter()
        .next()
        .and_then(|version| version.trustpub_data)
    {
        Some(data) => match data.provider.as_str() {
            "github" => Ok(TrustedUpload::GitHub {
                repository: data.repository.with_context(|| {
                    format!("crates.io versions of {name}: github trustpub_data missing repository")
                })?,
            }),
            "gitlab" => Ok(TrustedUpload::GitLab {
                project_path: data.project_path.with_context(|| {
                    format!(
                        "crates.io versions of {name}: gitlab trustpub_data missing project_path"
                    )
                })?,
            }),
            other => {
                bail!("crates.io versions of {name}: unknown trustpub_data provider {other:?}")
            }
        },
        None => Ok(TrustedUpload::Untrusted),
    }
}

/// One GitHub trusted publisher entry of a crate: the repository and the
/// workflow file whose OIDC token crates.io accepts for it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[non_exhaustive]
pub struct GithubConfig {
    /// The repository's owner, as GitHub spells it.
    pub repository_owner: String,
    /// The repository's name.
    pub repository_name: String,
    /// The calling workflow's file name under `.github/workflows/`.
    pub workflow_filename: String,
    /// The deployment environment the run must use, or `None` for any.
    pub environment: Option<String>,
}

/// What crates.io answered to a request for the trusted publishers of a crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedPublishers {
    /// The entries, in the order crates.io lists them.
    Listed(Vec<GithubConfig>),
    /// crates.io answered 400, which is how it refuses a token whose user does
    /// not own the crate (`list_by_crate` in crates.io's
    /// `src/controllers/trustpub/github_configs/list.rs`). The refusal belongs
    /// to this crate alone, so the caller can go on to the next one.
    Refused {
        /// crates.io's reason: the `detail` of each of its errors joined by
        /// `; `, or its body when that is not an errors document.
        detail: String,
    },
}

/// The most pages of trusted publisher entries one crate is read for.
/// crates.io pages them by the default page size, and a crate has a handful,
/// so more pages than this means its paging is broken and the run stops
/// instead of reading on.
pub(crate) const MAX_TRUSTED_PUBLISHER_PAGES: usize = 100;

/// The GitHub trusted publisher entries of `name`, from the crates.io API
/// under `base`.
///
/// crates.io serves them only to an owner. `token`, an owner's API token,
/// goes in the `Authorization` header of these requests and nowhere else.
/// No URL, log line, or error contains it.
///
/// Each page's `meta.next_page` is a query string for the same path
/// (`query_with_params` in crates.io's `src/util/request_helpers.rs`). It is
/// followed until it is null, a page contains no entries, or the entries reach
/// `meta.total`. A `next_page` that leads to a page already read, and more
/// than 100 pages, are errors, because following
/// them may never end.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - `token` cannot be an HTTP header value;
/// - a request fails;
/// - the API answers with a status other than 200 or 400, such as 403 for a
///   token it does not accept, or with 404;
/// - a body is not the entries JSON;
/// - a page's `next_page` leads to a page already read, or past the page cap;
/// - a page after the first answers 400, which is a broken read and not the
///   token's refusal.
///
/// A 400 on the first page is not an error but
/// [`TrustedPublishers::Refused`]: crates.io refuses a token whose user owns
/// no such crate there.
///
/// Only an API that gave no answer is a [`lookup::Unavailable`], under the
/// conditions of [`Check::lists`].
pub fn crates_io_github_configs(base: &str, name: &str, token: &str) -> Result<TrustedPublishers> {
    match trustpub_only::list_github_config_pages(
        base,
        name,
        token,
        FirstPageBadRequest::ReturnRefused,
    )? {
        ConfigPages::Listed(entries) => Ok(TrustedPublishers::Listed(entries)),
        ConfigPages::Refused(detail) => Ok(TrustedPublishers::Refused { detail }),
    }
}

/// What crates.io answered to a request to add a trusted publisher entry.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// 200: the entry exists now.
    Created,
    /// 409: the crate contains the most entries crates.io allows, which is 5.
    AtLimit {
        /// crates.io's reason.
        detail: String,
    },
    /// 400: crates.io refused the entry, as it does for a token whose user
    /// owns no such crate.
    Refused {
        /// crates.io's reason.
        detail: String,
    },
}

/// How often one request for a new entry is sent again after a 429, so one
/// entry takes at most 11 requests.
const MAX_RETRIES: usize = 10;

/// What one request to add an entry came back with.
enum HttpOutcome {
    /// An answer that ends the request.
    Answered(CreateOutcome),
    /// 429, with the `Retry-After` header's text.
    Limited(String),
}

/// Add a GitHub trusted publisher entry for `repository` and `workflow` to
/// `name`, through the crates.io API under `base`, with no environment, so a
/// run in any environment matches it.
///
/// `POST /trusted_publishing/github_configs` takes a token with the
/// `trusted-publishing` endpoint scope, which goes in the `Authorization`
/// header and nowhere else (`create` in crates.io's
/// `src/controllers/trustpub/github_configs/create.rs`). crates.io answers
/// 200, 409 for a crate that contains 5 entries, and 400 for a token whose user
/// does not own the crate.
///
/// On a 429 the call waits until the time `Retry-After` gives, as seconds or
/// as an HTTP date, and sends the request again, at most 10 times.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - `token` cannot be an HTTP header value;
/// - the request fails;
/// - the API answers with a status other than 200, 400, 409, and 429;
/// - a 429 has no `Retry-After` that is seconds or an HTTP date;
/// - the API answers 429 to the request and each of its 10 repeats, which names
///   the last `Retry-After`.
///
/// Only an API that gave no answer is a [`lookup::Unavailable`], under the
/// conditions of [`Check::lists`].
pub fn crates_io_add_github_config(
    base: &str,
    name: &str,
    token: &str,
    repository: &Repo,
    workflow: &str,
) -> Result<CreateOutcome> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!(
        "{}/trusted_publishing/github_configs",
        base.trim_end_matches('/')
    );
    let body = serde_json::json!({
        "github_config": {
            "crate": name,
            "repository_owner": repository.owner,
            "repository_name": repository.name,
            "workflow_filename": workflow,
            "environment": null,
        }
    })
    .to_string();
    let mut last = String::new();
    for retry in 0..=MAX_RETRIES {
        match block(post(&url, token, &body))? {
            HttpOutcome::Answered(added) => return Ok(added),
            HttpOutcome::Limited(retry_after) => {
                let wait = http_date::wait(&retry_after).with_context(|| {
                    format!(
                        "POST {url}: {}: Retry-After {retry_after:?} is neither seconds nor an HTTP date",
                        StatusCode::TOO_MANY_REQUESTS
                    )
                })?;
                if retry < MAX_RETRIES {
                    thread::sleep(wait);
                }
                last = retry_after;
            }
        }
    }
    bail!(
        "POST {url}: {}: crates.io limited the request {} times; the last Retry-After was {last}",
        StatusCode::TOO_MANY_REQUESTS,
        MAX_RETRIES + 1
    )
}

/// One request to add an entry, with `body` as its JSON.
async fn post(url: &str, token: &str, body: &str) -> Result<HttpOutcome> {
    let response = client()?
        .post(url)
        .header(AUTHORIZATION, sensitive(token)?)
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_owned())
        .send()
        .await
        .map_err(|error| unanswered(error, url))?;
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let header = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .with_context(|| format!("POST {url}: {status} with no Retry-After header"))?;
        return Ok(HttpOutcome::Limited(header.to_owned()));
    }
    if lookup::no_answer(
        status.as_u16(),
        response
            .headers()
            .get("x-ratelimit-remaining")
            .map(HeaderValue::as_bytes),
    ) {
        return Err(lookup::unavailable(anyhow::anyhow!("POST {url}: {status}")));
    }
    let outcome = match status {
        StatusCode::OK => return Ok(HttpOutcome::Answered(CreateOutcome::Created)),
        StatusCode::CONFLICT | StatusCode::BAD_REQUEST => status,
        other => bail!("POST {url}: {other}"),
    };
    let text = response
        .text()
        .await
        .map_err(|error| unanswered(error, url))?;
    let detail = Some(reason(&text))
        .filter(|found| !found.is_empty())
        .unwrap_or_else(|| outcome.to_string());
    Ok(HttpOutcome::Answered(if outcome == StatusCode::CONFLICT {
        CreateOutcome::AtLimit { detail }
    } else {
        CreateOutcome::Refused { detail }
    }))
}

/// The reason in a crates.io error response, `{"errors":[{"detail":"..."}]}`:
/// each non-blank `detail`, trimmed, joined by `; `. A body of another shape is
/// its own reason, trimmed, and an empty one reads as the status, so the
/// message never names an empty reason.
pub(crate) fn refusal(body: &str) -> String {
    let reason = reason(body);
    if reason.is_empty() {
        StatusCode::BAD_REQUEST.to_string()
    } else {
        reason
    }
}

/// The reason in a crates.io error response, as [`refusal`] reads it, or an
/// empty string when the response gives none.
pub(crate) fn reason(body: &str) -> String {
    serde_json::from_str::<ApiErrors>(body).map_or_else(
        |_| body.trim().to_owned(),
        |parsed| {
            parsed
                .errors
                .iter()
                .map(|error| error.detail.trim())
                .filter(|detail| !detail.is_empty())
                .collect::<Vec<_>>()
                .join("; ")
        },
    )
}

/// The crates.io owners response.
#[derive(serde::Deserialize)]
struct Owners {
    users: Vec<Owner>,
}

/// One owner in the owners response.
#[derive(serde::Deserialize)]
struct Owner {
    login: String,
    /// `user` or `team`.
    kind: String,
}

/// The crates.io versions response, newest first under `sort=date`.
#[derive(serde::Deserialize)]
struct Versions {
    versions: Vec<VersionData>,
}

/// One version in the versions response.
#[derive(serde::Deserialize)]
struct VersionData {
    /// `null` for a version not published through trusted publishing.
    #[serde(default)]
    trustpub_data: Option<TrustpubData>,
}

/// A version's `trustpub_data`, deserialized directly without serde tag
/// buffering.
#[derive(serde::Deserialize)]
struct TrustpubData {
    provider: String,
    #[serde(default)]
    repository: Option<String>,
    #[serde(default)]
    project_path: Option<String>,
}

/// The paging part of the entries response.
#[derive(serde::Deserialize)]
pub(crate) struct GithubConfigsMeta {
    /// The query string of the next page, or `None` on the last.
    pub(crate) next_page: Option<String>,
    /// How many entries the crate has over every page.
    pub(crate) total: usize,
}

/// A crates.io error response.
#[derive(serde::Deserialize)]
struct ApiErrors {
    errors: Vec<ApiError>,
}

/// One error in a crates.io error response.
#[derive(serde::Deserialize)]
struct ApiError {
    detail: String,
}

/// One line of a crate's index file.
#[derive(serde::Deserialize)]
struct IndexRecord {
    vers: String,
    #[serde(default)]
    yanked: bool,
}

/// What the server at a URL answered.
pub(crate) enum QueryReply {
    /// 200, with its body.
    Body(String),
    /// 404, which the index and the API both answer for a crate they do not
    /// have.
    NotFound,
    /// 400, with its body: crates.io's refusal of a token for a crate its user
    /// does not own.
    BadRequest(String),
}

/// The body at `url`, or `None` on a 404, which the index and the API both
/// answer for a crate they do not have. A 400 is an error here: only the
/// trusted publishers request reads it as a refusal.
async fn fetch(url: &str, token: Option<&str>) -> Result<Option<String>> {
    match answer(url, token).await? {
        QueryReply::Body(body) => Ok(Some(body)),
        QueryReply::NotFound => Ok(None),
        QueryReply::BadRequest(_) => bail!("GET {url}: {}", StatusCode::BAD_REQUEST),
    }
}

/// What the server at `url` answered. With `token`, the request carries it as
/// its `Authorization` header, the raw token as cargo sends it, marked
/// sensitive so no debug output shows it. Any status but 200, 400, and 404 is
/// an error, a [`lookup::Unavailable`] when the server gave no answer.
pub(crate) async fn answer(url: &str, token: Option<&str>) -> Result<QueryReply> {
    let mut request = client()?.get(url);
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, sensitive(token)?);
    }
    let response = request
        .send()
        .await
        .map_err(|error| unanswered(error, url))?;
    match response.status() {
        StatusCode::OK => Ok(QueryReply::Body(
            response
                .text()
                .await
                .map_err(|error| unanswered(error, url))?,
        )),
        StatusCode::NOT_FOUND => Ok(QueryReply::NotFound),
        StatusCode::BAD_REQUEST => Ok(QueryReply::BadRequest(
            response
                .text()
                .await
                .map_err(|error| unanswered(error, url))?,
        )),
        status
            if lookup::no_answer(
                status.as_u16(),
                response
                    .headers()
                    .get("x-ratelimit-remaining")
                    .map(HeaderValue::as_bytes),
            ) =>
        {
            Err(lookup::unavailable(anyhow::anyhow!("GET {url}: {status}")))
        }
        status => bail!("GET {url}: {status}"),
    }
}

/// The HTTP client every crates.io request uses.
pub(crate) fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(user_agent())
        .timeout(INDEX_TIMEOUT)
        .build()
        .context("HTTP client")
}

/// `token` as an `Authorization` value, the raw token as cargo sends it,
/// marked sensitive so no debug output shows it.
pub(crate) fn sensitive(token: &str) -> Result<HeaderValue> {
    let mut value = HeaderValue::from_str(token)
        .context("the crates.io token contains a character an HTTP header cannot carry")?;
    value.set_sensitive(true);
    Ok(value)
}

/// `error` from a request to `url`, marked as a [`lookup::Unavailable`] when
/// the index gave no answer. The request could not connect, which covers DNS,
/// or it timed out. Or the body broke off while it was read: a reset, or a
/// timeout reqwest 0.13 reports as a body error.
pub(crate) fn unanswered(error: reqwest::Error, url: &str) -> anyhow::Error {
    let no_answer = error.is_connect() || error.is_timeout() || error.is_body();
    let error = anyhow::Error::new(error).context(format!("GET {url}"));
    if no_answer {
        lookup::unavailable(error)
    } else {
        error
    }
}

/// Automated clients must identify themselves to crates.io, as its
/// [data access policy] requires.
///
/// [data access policy]: https://crates.io/data-access
fn user_agent() -> String {
    format!(
        "verctl/{} (+{})",
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_REPOSITORY")
    )
}

/// Run a `query` in `dir`: listed when it exits zero and one of its stdout
/// lines, trimmed of whitespace and quotes, is `version`.
fn query_lists(argv: &[String], dir: &Path, version: &str, env: &[(&str, &str)]) -> Result<bool> {
    match process::run_in(argv, dir, env, QUERY_TIMEOUT) {
        Ok(stdout) => Ok(stdout
            .lines()
            .any(|line| line.trim().trim_matches(['"', '\'']) == version)),
        Err(error) if is_exit_failure(&error) => Ok(false),
        Err(error) if error.is::<process::TimedOut>() => Err(lookup::unavailable(error)),
        Err(error) => Err(error),
    }
}

/// Whether an error from [`process::run_in`] is the command exiting non-zero.
/// A `query` uses that exit for "not listed". A failure to run it is another
/// case.
fn is_exit_failure(error: &anyhow::Error) -> bool {
    error.downcast_ref::<process::ExitFailure>().is_some()
}

/// Ask `check` until it lists `version`. Pause between asks, using each entry
/// of `delays` in turn.
/// A crate is read from `index`, and a `query` runs with `env` set, as
/// [`Check::lists`] describes.
///
/// The publish already happened. A failed check (an index timeout, a 5xx)
/// therefore counts as "not listed yet" for that round and does not fail the
/// release. Only the last round's error is reported.
///
/// # Errors
///
/// Returns an error when the registry still does not list `version` after the
/// last pause, carrying the last round's check error when it had one.
pub fn wait_listed(
    check: &Check,
    index: &str,
    coord: &str,
    version: &str,
    env: &[(&str, &str)],
    delays: &[Duration],
) -> Result<()> {
    let mut last_error = None;
    for delay in delays {
        thread::sleep(*delay);
        match check.lists(index, version, env) {
            Ok(true) => return Ok(()),
            Ok(false) => last_error = None,
            Err(error) => last_error = Some(error),
        }
    }
    if let Some(error) = last_error {
        return Err(error.context(format!(
            "{coord}: the registry check failed after the publish"
        )));
    }
    bail!("{coord}: the publisher exited zero, but the registry does not list {version}")
}

pub(crate) fn block<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?
        .block_on(future)
}

#[cfg(test)]
mod tests;
