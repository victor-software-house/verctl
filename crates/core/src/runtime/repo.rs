//! GitHub repository slug and remote URL parsing.

use std::fmt;

use anyhow::{Error, Result, anyhow, ensure};
use ctl_core::{
    git::{RemoteRepo, RepoSlug, parse_remote as parse_git_remote, parse_slug as parse_git_slug},
    text::normalize_host,
};

use super::env::github_server_url;

/// A GitHub repository, as `owner/name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The user or organization that owns the repository.
    pub owner: String,
    /// The repository name, without a `.git` suffix.
    pub name: String,
}

impl fmt::Display for Repo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { owner, name } = self;
        write!(f, "{owner}/{name}")
    }
}

impl From<RepoSlug> for Repo {
    fn from(slug: RepoSlug) -> Self {
        let RepoSlug { owner, name } = slug;
        Self { owner, name }
    }
}

impl From<RemoteRepo> for Repo {
    fn from(remote: RemoteRepo) -> Self {
        Self::from(RepoSlug::from(remote))
    }
}

/// Parses an `owner/name` slug.
///
/// # Errors
///
/// Returns an error when `slug` has no `/`, an empty owner or name, or more
/// than one `/`.
pub fn parse_slug(slug: &str) -> Result<Repo> {
    parse_git_slug(slug)
        .map(Repo::from)
        .map_err(|_err| anyhow!("GITHUB_REPOSITORY must be owner/name"))
}

/// Parses an ssh or https remote URL on `github.com`, a `*.github.com` host,
/// or the host configured by `GITHUB_SERVER_URL`.
///
/// # Errors
///
/// Returns an error when the URL is not an ssh or http(s) URL with a path.
/// It also returns one when its host is not GitHub or the path is not
/// `owner/name`.
pub fn parse_remote(url: &str) -> Result<Repo> {
    parse_remote_on(url, &github_server_url())
}

/// Parses an ssh or https remote URL against `github.com`, `*.github.com`, or
/// the host of `server_url`.
///
/// # Errors
///
/// Returns an error when the URL is not an ssh or http(s) URL with a path,
/// when its host does not match GitHub or `server_url`, or when the path is
/// not `owner/name`.
pub fn parse_remote_on(url: &str, server_url: &str) -> Result<Repo> {
    let parsed = parse_git_remote(url).map_err(Error::new)?;
    ensure!(
        is_github_host(&parsed.host, server_url),
        "origin is not GitHub ({})",
        parsed.host
    );
    Ok(parsed.into())
}

fn is_github_host(host: &str, server_url: &str) -> bool {
    let host = normalize_host(host);
    if host == "github.com" || host.ends_with(".github.com") {
        return true;
    }
    let configured = server_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| server_url.trim().strip_prefix("http://"))
        .and_then(|rest| rest.split('/').next())
        .map(normalize_host)
        .filter(|value| !value.is_empty());
    configured.is_some_and(|server_host| host == server_host)
}

#[cfg(test)]
mod tests;
