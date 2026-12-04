//! GitHub repository slug and remote URL parsing.

use anyhow::{Context, Result, ensure};

use super::env::github_server_url;

/// A GitHub repository, as `owner/name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The user or organization that owns the repository.
    pub owner: String,
    /// The repository name, without a `.git` suffix.
    pub name: String,
}

/// Parses an `owner/name` slug.
///
/// # Errors
///
/// Returns an error when `slug` has no `/`, an empty owner or name, or more
/// than one `/`.
pub fn parse_slug(slug: &str) -> Result<Repo> {
    let (owner, name) = slug
        .split_once('/')
        .context("GITHUB_REPOSITORY must be owner/name")?;
    ensure!(
        !owner.is_empty() && !name.is_empty() && !name.contains('/'),
        "GITHUB_REPOSITORY must be owner/name"
    );
    Ok(Repo {
        owner: owner.to_owned(),
        name: name.trim_end_matches(".git").to_owned(),
    })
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
    let url = url.trim();
    if let Some(rest) = url.strip_prefix("git@") {
        let (host, path) = rest
            .split_once(':')
            .context("ssh remote must be git@host:owner/name")?;
        ensure!(
            is_github_host(host, server_url),
            "origin is not GitHub ({host})"
        );
        return parse_slug(path);
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("ssh://git@"))
        .context("origin URL is not ssh or https")?;
    let (host, path) = rest.split_once('/').context("origin URL has no path")?;
    ensure!(
        is_github_host(host, server_url),
        "origin is not GitHub ({host})"
    );
    parse_slug(path)
}

fn is_github_host(host: &str, server_url: &str) -> bool {
    if host == "github.com" || host.ends_with(".github.com") {
        return true;
    }
    let configured = server_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| server_url.trim().strip_prefix("http://"))
        .and_then(|rest| rest.split('/').next())
        .filter(|value| !value.is_empty());
    configured.is_some_and(|server_host| {
        host == server_host
            || server_host
                .split_once(':')
                .is_some_and(|(only_host, _)| host == only_host)
    })
}

#[cfg(test)]
mod tests;
