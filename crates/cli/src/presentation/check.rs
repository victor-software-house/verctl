use ctl_core::prelude::{Column, Document, Fields, Notice, NoticeLevel, Outcome, Present, Table};
use serde::Serialize;
use verctl::{registry_check, semver_check, trust_check, versions};

use super::registry::{registry_details, registry_summary, trust_details, trust_summary};
use super::with_warnings;

#[derive(Serialize)]
pub(crate) struct SemverReport {
    pub(crate) crates: Vec<semver_check::Row>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

impl Present for SemverReport {
    fn present(&self) -> Document {
        if self.crates.is_empty() {
            return with_warnings(
                Document::new().fields(Fields::new().row("no-op", "no crates.io crate")),
                &self.notices,
            );
        }
        let table = self.crates.iter().fold(
            Table::new([
                Column::id("name"),
                Column::text("version"),
                Column::text("baseline"),
                Column::text("semver"),
            ]),
            |table, line| {
                let decision = match line.decision {
                    semver_check::Decision::Passed => "passed",
                    semver_check::Decision::Failed => "failed",
                    semver_check::Decision::MinorPending => "skipped: minor fragment",
                    semver_check::Decision::BreakingPatch => "skipped: patch! fragment",
                    semver_check::Decision::VersionMoved => "skipped: minor moved",
                    semver_check::Decision::Unpublished => "skipped: unpublished",
                };
                table.row([
                    line.name.clone(),
                    line.version.clone(),
                    line.baseline.clone().unwrap_or_else(|| "-".into()),
                    decision.to_owned(),
                ])
            },
        );
        with_warnings(Document::new().table(table), &self.notices)
    }
}

/// What `check` found: one result per check that ran, in the order
/// `cli::Check` declares them.
#[derive(Serialize)]
pub(crate) struct CheckReport {
    pub(crate) checks: Vec<CheckResult>,
}

/// The result of one check that finished. A check that cannot finish fails
/// the run with its own error, so it has no result here.
#[derive(Serialize)]
#[serde(tag = "check", rename_all = "kebab-case")]
pub(crate) enum CheckResult {
    /// Every pending fragment parses, and `version` would accept it.
    Fragments {
        /// How many fragments are pending.
        ok: usize,
    },
    /// Every served file and pin matches what `render` writes.
    Served,
    /// The manifests' versions against the default branch.
    Versions(VersionCheckReport),
    /// Each crates.io crate's existence and owners, and how its newest
    /// version was published.
    Registry(registry_check::Report),
    /// Each crates.io crate's trusted publisher entry.
    Trust(trust_check::Report),
}

impl Present for CheckReport {
    /// One row per check, then each check's details in the same order: the
    /// drifted versions, the crates of `registry` and `trust`, and their
    /// notices.
    fn present(&self) -> Document {
        let mut fields = Fields::new();
        for check in &self.checks {
            fields = match check {
                CheckResult::Fragments { ok } => {
                    fields.row("fragments", format!("ok, {ok} fragment(s)"))
                }
                CheckResult::Served => fields.row("served", "ok"),
                CheckResult::Versions(report) => fields.row("versions", report.summary()),
                CheckResult::Registry(report) => fields.row("registry", registry_summary(report)),
                CheckResult::Trust(report) => fields.row("trust", trust_summary(report)),
            };
        }
        self.checks.iter().fold(
            Document::new().fields(fields),
            |document, check| match check {
                CheckResult::Versions(report) => report.details(document),
                CheckResult::Registry(report) => registry_details(report, document),
                CheckResult::Trust(report) => trust_details(report, document),
                CheckResult::Fragments { ok: _ } | CheckResult::Served => document,
            },
        )
    }

    /// An error when any check failed, after every row is shown.
    fn outcome(&self) -> Outcome {
        let failed = self.checks.iter().any(|check| match check {
            CheckResult::Versions(report) => !report.drifted().is_empty(),
            CheckResult::Registry(report) => !report.failures().is_empty(),
            CheckResult::Trust(report) => !report.failures().is_empty(),
            CheckResult::Fragments { ok: _ } | CheckResult::Served => false,
        });
        if failed { Outcome::Error } else { Outcome::Success }
    }
}

#[derive(Serialize)]
pub(crate) struct VersionCheckReport {
    pub(crate) skip: Option<String>,
    pub(crate) rows: Vec<versions::Row>,
    /// The rules skipped because the config at the merge-base does not load.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

impl VersionCheckReport {
    fn drifted(&self) -> Vec<&versions::Row> {
        self.rows.iter().filter(|row| row.drifted()).collect()
    }

    fn failure(&self) -> Option<String> {
        let report = versions::Report {
            skip: self.skip.clone(),
            rows: self.rows.clone(),
            notices: Vec::new(),
        };
        report.require_clean().err().map(|error| error.to_string())
    }
}

impl VersionCheckReport {
    /// `document` with one warning per skipped rule.
    fn with_notices(&self, document: Document) -> Document {
        self.notices.iter().fold(document, |document, notice| {
            document.notice(Notice::new(NoticeLevel::Warning, notice.clone()))
        })
    }
}

impl VersionCheckReport {
    /// The one-line result: why the comparison was skipped, `match`, or
    /// `differ`.
    fn summary(&self) -> String {
        match &self.skip {
            Some(skip) => format!("exempt, {skip}"),
            None if self.drifted().is_empty() => "match".to_owned(),
            None => "differ".to_owned(),
        }
    }

    /// `document` with the drifted versions, one warning per skipped rule,
    /// and the error that names each drifted package.
    fn details(&self, document: Document) -> Document {
        let drifted = self.drifted();
        if self.skip.is_some() || drifted.is_empty() {
            return self.with_notices(document);
        }
        let table = drifted.iter().fold(
            Table::new([
                Column::id("name"),
                Column::text("default"),
                Column::text("local"),
            ]),
            |table, row| {
                table.row([
                    row.name.clone(),
                    row.remote.clone().unwrap_or_else(|| "-".into()),
                    row.local.clone(),
                ])
            },
        );
        let document = self.with_notices(document.table(table));
        if let Some(message) = self.failure() {
            document.notice(Notice::new(NoticeLevel::Error, message))
        } else {
            document
        }
    }
}
