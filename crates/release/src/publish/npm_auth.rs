//! npm upload authentication (GitHub Actions OIDC or token) and keyless
//! Sigstore v0.3 provenance attachment.

use std::{env, time::Duration};

use anyhow::{Context, Result, bail};
use verctl_github as github;
use verctl_registry::npm::{
    FULCIO_URL, GithubProvenanceContext, NPM_REGISTRY, PackedNpmPackage, REKOR_URL,
    SIGSTORE_BUNDLE_V03_MEDIA_TYPE, SIGSTORE_OIDC_AUDIENCE, build_github_slsa_statement,
    is_github_packages_registry, npm_exchange_oidc_token, npm_oidc_audience, npm_package_is_public,
    sign_npm_provenance,
};

use crate::publisher::{NpmAccess, NpmAuth, NpmProvenance, NpmUpload};

const OIDC_URL_ENV: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";
const OIDC_TOKEN_ENV: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";
const OIDC_TIMEOUT: Duration = Duration::from_secs(30);

/// Resolved npm upload credential and whether it came from GitHub Actions OIDC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedNpmAuth {
    pub(super) token: String,
    pub(super) used_oidc: bool,
}

fn read_non_empty_env(name: &str) -> Option<String> {
    env::var(name).ok().filter(|val| !val.is_empty())
}

pub(super) fn is_public_npm_registry(registry_url: &str) -> bool {
    registry_url.trim_end_matches('/') == NPM_REGISTRY
}

fn fetch_github_oidc_jwt(audience: &str, context: &str) -> Result<String> {
    let url = read_non_empty_env(OIDC_URL_ENV).with_context(|| {
        format!(
            "{context} needs {OIDC_URL_ENV} and {OIDC_TOKEN_ENV} (grant id-token: write on GitHub Actions)"
        )
    })?;
    let req_token = read_non_empty_env(OIDC_TOKEN_ENV).with_context(|| {
        format!(
            "{context} needs {OIDC_URL_ENV} and {OIDC_TOKEN_ENV} (grant id-token: write on GitHub Actions)"
        )
    })?;
    github::fetch_oidc_token(&url, &req_token, audience, OIDC_URL_ENV, OIDC_TIMEOUT)
}

fn exchange_github_npm_oidc(registry_url: &str, package_name: &str) -> Result<ResolvedNpmAuth> {
    let audience = npm_oidc_audience(registry_url)?;
    let id_token =
        fetch_github_oidc_jwt(&audience, &format!("npm OIDC publish for {package_name}"))?;
    let token = npm_exchange_oidc_token(registry_url, package_name, &id_token)?;
    Ok(ResolvedNpmAuth {
        token,
        used_oidc: true,
    })
}

pub(super) fn resolve_npm_token(
    npm: &NpmUpload,
    package_name: &str,
    env_token: Option<(&str, &str)>,
    github_token: Option<&str>,
) -> Result<ResolvedNpmAuth> {
    resolve_npm_token_with(
        npm,
        package_name,
        env_token,
        |key| {
            read_non_empty_env(key).or_else(|| {
                (key == "GITHUB_TOKEN")
                    .then_some(github_token)
                    .flatten()
                    .filter(|val| !val.is_empty())
                    .map(str::to_owned)
            })
        },
        exchange_github_npm_oidc,
    )
}

pub(super) fn resolve_npm_token_with<Env, Exchange>(
    npm: &NpmUpload,
    package_name: &str,
    env_token: Option<(&str, &str)>,
    get_env: Env,
    exchange_oidc: Exchange,
) -> Result<ResolvedNpmAuth>
where
    Env: Fn(&str) -> Option<String>,
    Exchange: Fn(&str, &str) -> Result<ResolvedNpmAuth>,
{
    let explicit = env_token
        .map(|(_, val)| val)
        .filter(|val| !val.is_empty())
        .map(str::to_owned);
    match npm.auth {
        NpmAuth::Oidc => exchange_oidc(&npm.registry, package_name),
        NpmAuth::Token => explicit
            .or_else(|| {
                is_github_packages_registry(&npm.registry)
                    .then(|| get_env("GITHUB_TOKEN"))
                    .flatten()
            })
            .map(|token| ResolvedNpmAuth {
                token,
                used_oidc: false,
            })
            .with_context(|| {
                format!(
                    "npm token publish for {package_name} needs VERCTL_REGISTRY_TOKEN (or GITHUB_TOKEN for npm.pkg.github.com)"
                )
            }),
        NpmAuth::Auto => {
            let is_github_pkg = is_github_packages_registry(&npm.registry);
            let token =
                explicit.or_else(|| is_github_pkg.then(|| get_env("GITHUB_TOKEN")).flatten());
            if let Some(token) = token {
                Ok(ResolvedNpmAuth {
                    token,
                    used_oidc: false,
                })
            } else if !is_github_pkg
                && get_env(OIDC_URL_ENV).is_some()
                && get_env(OIDC_TOKEN_ENV).is_some()
            {
                exchange_oidc(&npm.registry, package_name)
            } else {
                bail!(
                    "npm publish for {package_name} to {} needs id-token: write (OIDC) or VERCTL_REGISTRY_TOKEN",
                    npm.registry
                )
            }
        }
    }
}

/// Decide whether Sigstore v0.3 provenance should be signed and attached for
/// `npm` + `auth`, and when eligible, sign via Fulcio v2 + Rekor v1 and attach
/// to `packed`.
pub(super) fn maybe_attach_npm_provenance(
    npm: &NpmUpload,
    auth: &ResolvedNpmAuth,
    packed: &mut PackedNpmPackage,
) -> Result<()> {
    maybe_attach_npm_provenance_with(
        npm,
        auth,
        packed,
        FULCIO_URL,
        REKOR_URL,
        read_non_empty_env,
        fetch_github_oidc_jwt,
    )
}

pub(super) fn should_attach_provenance<Env, CheckPublic>(
    npm: &NpmUpload,
    auth: &ResolvedNpmAuth,
    package_name: &str,
    get_env: &Env,
    check_public: CheckPublic,
) -> Result<bool>
where
    Env: Fn(&str) -> Option<String>,
    CheckPublic: FnOnce(&str, &str, &str) -> Result<Option<bool>>,
{
    match npm.provenance {
        NpmProvenance::Never => Ok(false),
        NpmProvenance::Always => Ok(true),
        NpmProvenance::Auto => {
            let eligible = auth.used_oidc
                && is_public_npm_registry(&npm.registry)
                && get_env("GITHUB_REPOSITORY_VISIBILITY")
                    .is_some_and(|v| v.eq_ignore_ascii_case("public"));
            Ok(eligible
                && check_public(&npm.registry, package_name, &auth.token)?
                    .unwrap_or(npm.access == NpmAccess::Public))
        }
    }
}

pub(super) fn maybe_attach_npm_provenance_with<Env, Oidc>(
    npm: &NpmUpload,
    auth: &ResolvedNpmAuth,
    packed: &mut PackedNpmPackage,
    fulcio_url: &str,
    rekor_url: &str,
    get_env: Env,
    fetch_oidc: Oidc,
) -> Result<()>
where
    Env: Fn(&str) -> Option<String>,
    Oidc: Fn(&str, &str) -> Result<String>,
{
    if !should_attach_provenance(npm, auth, &packed.name, &get_env, npm_package_is_public)? {
        return Ok(());
    }
    let ctx = GithubProvenanceContext::from_lookup(get_env)?;
    let statement =
        build_github_slsa_statement(&packed.name, &packed.version, &packed.tarball_bytes, &ctx);
    let sigstore_jwt = fetch_oidc(
        SIGSTORE_OIDC_AUDIENCE,
        &format!(
            "npm Sigstore provenance for {}@{}",
            packed.name, packed.version
        ),
    )?;
    let bundle_json = sign_npm_provenance(&statement, &sigstore_jwt, fulcio_url, rekor_url)?;
    packed.attach_provenance(SIGSTORE_BUNDLE_V03_MEDIA_TYPE, &bundle_json);
    Ok(())
}
