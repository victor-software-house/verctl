use ctl_core::{Document, Outcome, Present, doc};
use serde::Serialize;
use verctl::{
    registry_check,
    semver_check::{self, Decision},
    trust_check, versions,
};

use super::{
    registry::{registry_details, registry_summary, trust_details, trust_summary},
    with_warnings,
};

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
                doc! {
                    fields {
                        "no-op" => "no crates.io crate",
                    }
                },
                &self.notices,
            );
        }
        with_warnings(
            doc! {
                table {
                    head { id("name"), "version", "baseline", "semver" }
                    @for line in &self.crates {
                        row {
                            line.name.as_str(),
                            line.version.as_str(),
                            line.baseline.as_deref().unwrap_or("-"),
                            match line.decision {
                                Decision::Passed => "passed",
                                Decision::Failed => "failed",
                                Decision::MinorPending => "skipped: minor fragment",
                                Decision::BreakingPatch => "skipped: patch! fragment",
                                Decision::VersionMoved => "skipped: minor moved",
                                Decision::Unpublished => "skipped: unpublished",
                            },
                        }
                    }
                }
            },
            &self.notices,
        )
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
        doc! {
            fields {
                @for check in &self.checks {
                    @match check {
                        CheckResult::Fragments { ok } => {
                            "fragments" => format!("ok, {ok} fragment(s)"),
                        }
                        CheckResult::Served => {
                            "served" => "ok",
                        }
                        CheckResult::Versions(report) => {
                            "versions" => report.summary(),
                        }
                        CheckResult::Registry(report) => {
                            "registry" => registry_summary(report),
                        }
                        CheckResult::Trust(report) => {
                            "trust" => trust_summary(report),
                        }
                    }
                }
            }
            @for check in &self.checks {
                @match check {
                    CheckResult::Versions(report) => { (report.details()) }
                    CheckResult::Registry(report) => { (registry_details(report)) }
                    CheckResult::Trust(report) => { (trust_details(report)) }
                    CheckResult::Fragments { ok: _ } | CheckResult::Served => {}
                }
            }
        }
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
#[serde(transparent)]
pub(crate) struct VersionCheckReport(pub(crate) versions::Report);

impl VersionCheckReport {
    fn drifted(&self) -> Vec<&versions::Row> {
        self.0.drifted()
    }

    fn failure(&self) -> Option<String> {
        self.0.require_clean().err().map(|error| error.to_string())
    }

    /// The one-line result: why the comparison was skipped, `match`, or
    /// `differ`.
    fn summary(&self) -> String {
        match &self.0.skip {
            Some(skip) => format!("exempt, {skip}"),
            None if self.drifted().is_empty() => "match".to_owned(),
            None => "differ".to_owned(),
        }
    }

    /// The drifted versions, one warning per skipped rule, and the error that
    /// names each drifted package.
    fn details(&self) -> Document {
        let drifted = self.drifted();
        if self.0.skip.is_some() || drifted.is_empty() {
            return with_warnings(Document::new(), &self.0.notices);
        }
        doc! {
            table {
                head { id("name"), "default", "local" }
                @for row in drifted {
                    row {
                        row.name.as_str(),
                        row.remote.as_deref().unwrap_or("-"),
                        row.local.as_str(),
                    }
                }
            }
            @for notice in &self.0.notices {
                notice(warning) { (notice.as_str()) }
            }
            @if let Some(message) = self.failure() {
                notice(error) { (message) }
            }
        }
    }
}
