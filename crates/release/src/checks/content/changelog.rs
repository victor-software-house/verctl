//! Replaying and comparing Version PR CHANGELOG sections offline.
//!
//! `verctl version --pr` renders each package's section from the consumed
//! fragments, any recovered candidate fragments, offline git commit/PR origins,
//! and dependent rewrite entries.
//!
//! When running with a GitHub token, it may also append an external-author
//! credit (` by [@login](<server>/login)`) inside a pull-request reference.
//! Offline replay renders the expected section without network calls and
//! tolerates only valid, non-internal credits inside matching PR links.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::{fs, slice};

use anyhow::{Context as _, Result};
use ctl_core::formatdoc;
use verctl_core::changelog::{Dependency, utc_date_today};
use verctl_core::config::{Changelog, Config};
use verctl_core::env::github_server_url;
use verctl_core::fragment::{self, Fragment};
use verctl_core::repo::parse_remote_on;
use verctl_git::{self as git, MergeBase};

use super::relative;
use crate::prepare::PlanEntry;
use crate::release::{self, SectionOptions};

/// Inputs needed to render and compare every planned package's CHANGELOG
/// section against HEAD.
pub(super) struct Context<'a> {
    pub(super) scratch: &'a Path,
    pub(super) replay_root: &'a Path,
    pub(super) base: &'a MergeBase,
    pub(super) dir_rel: &'a Path,
    pub(super) config: &'a Config,
    pub(super) plan: &'a [PlanEntry],
    pub(super) fragments: &'a [Fragment],
    pub(super) dependencies: &'a BTreeMap<String, Vec<Dependency>>,
}

/// Render each planned package's expected CHANGELOG section into `scratch`,
/// recording written relative paths and any missing sections.
pub(super) fn replay(ctx: &Context<'_>, written: &mut BTreeSet<String>) -> Result<Vec<String>> {
    let workdir = ctx.base.workdir();
    let workdir_dir = workdir.join(ctx.dir_rel);
    let recovered = release::recovered_fragments_from(
        workdir,
        ctx.base.base_sha(),
        ctx.scratch,
        &workdir_dir,
        ctx.plan,
        ctx.fragments,
    )?;
    let origins = release::origins_from(
        workdir,
        ctx.base.base_sha(),
        ctx.scratch,
        ctx.fragments,
        &recovered,
    )?;
    let shown: Vec<Fragment> = recovered
        .iter()
        .map(|entry| entry.fragment.clone())
        .chain(ctx.fragments.iter().cloned())
        .collect();
    let server = github_server_url();
    let pr_base = git::origin_url(workdir)
        .ok()
        .and_then(|url| parse_remote_on(&url, &server).ok())
        .map(|repo| format!("{server}/{}/{}/pull/", repo.owner, repo.name));
    let scratch_dir = ctx.scratch.join(ctx.dir_rel);
    let header = fragment::load_release_header(&scratch_dir)?;
    let custom_template = ctx
        .config
        .changelog
        .template
        .as_ref()
        .map(|path| {
            let full = ctx.replay_root.join(path);
            fs::read_to_string(&full)
                .with_context(|| format!("read changelog template {}", full.display()))
        })
        .transpose()?;
    let compare_urls = release::compare_urls_from(ctx.config, workdir, ctx.replay_root, ctx.plan);
    let mut problems = Vec::new();
    for entry in ctx.plan {
        let path = ctx
            .config
            .find(&entry.name)?
            .changelog_path(ctx.replay_root);
        let rel = relative(&path, ctx.scratch)?;
        let head = fs::read_to_string(workdir.join(&rel)).unwrap_or_default();
        let fallback_date = ctx.config.changelog.dates.then(utc_date_today);
        let date = if ctx.config.changelog.dates {
            release::heading_date_for(&head, &entry.name, &entry.to).or(fallback_date.as_deref())
        } else {
            None
        };
        let options = SectionOptions {
            date,
            compare_urls: &compare_urls,
            summary: header.as_ref().map(|hdr| hdr.summary.as_str()),
            template: custom_template.as_deref(),
        };
        let expected = release::render_release_notes(
            slice::from_ref(entry),
            &shown,
            &origins,
            ctx.dependencies,
            &options,
        )?
        .changelog;
        match release::changelog_section_for(&head, &entry.name, &entry.to) {
            Some(actual) => {
                let section = matched_or_expected(
                    &actual,
                    expected,
                    pr_base.as_deref(),
                    &server,
                    &ctx.config.changelog,
                );
                release::prepend_changelog(&path, &section)?;
                written.insert(rel);
            }
            None => problems.push(format!(
                "{rel}: has no section for {} {}",
                entry.name, entry.to
            )),
        }
    }
    Ok(problems)
}

fn matched_or_expected(
    actual: &str,
    expected: String,
    pr_base: Option<&str>,
    server: &str,
    changelog: &Changelog,
) -> String {
    let normalized = strip_pr_external_credits(actual, pr_base, server, changelog);
    if normalized.trim_end() == expected.trim_end() {
        with_section_gap(actual)
    } else {
        expected
    }
}

fn with_section_gap(section: &str) -> String {
    let trimmed = section.trim_end();
    formatdoc! {"
        {trimmed}

    "}
}

/// Remove verified external-author credits (` by [@login](<server>/login)`)
/// inside pull-request references `[#N](<pr_base>N) by
/// [@login](<server>/login)` when `login` is not in
/// `changelog.internal_authors`.
fn strip_pr_external_credits(
    text: &str,
    pr_base: Option<&str>,
    server: &str,
    changelog: &Changelog,
) -> String {
    let Some(pr_base) = pr_base else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[#") {
        let Some((before, candidate)) = rest.split_at_checked(start) else {
            break;
        };
        out.push_str(before);
        if let Some((clean, consumed)) = parse_credited_pr(candidate, pr_base, server, changelog) {
            out.push_str(&clean);
            rest = candidate.get(consumed..).unwrap_or_default();
        } else {
            out.push_str("[#");
            rest = candidate.strip_prefix("[#").unwrap_or_default();
        }
    }
    out.push_str(rest);
    out
}

/// If `candidate` begins with `[#<N>](<pr_base><N>) by
/// [@<login>](<server>/<login>)` for a non-internal GitHub login, return the
/// uncredited `[#<N>](<pr_base><N>)` and the number of bytes consumed.
fn parse_credited_pr(
    candidate: &str,
    pr_base: &str,
    server: &str,
    changelog: &Changelog,
) -> Option<(String, usize)> {
    let after_open = candidate.strip_prefix("[#")?;
    let (number, after_num) = after_open.split_once("](")?;
    if number.is_empty() || !number.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    let expected_url = format!("{pr_base}{number}) by [@");
    let after_by = after_num.strip_prefix(&expected_url)?;
    let (login, after_login) = after_by.split_once("](")?;
    if login.is_empty()
        || !login
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || changelog.is_internal(login)
    {
        return None;
    }
    let expected_user_url = format!("{server}/{login})");
    let remainder = after_login.strip_prefix(&expected_user_url)?;
    let consumed = candidate.len() - remainder.len();
    Some((format!("[#{number}]({pr_base}{number})"), consumed))
}
