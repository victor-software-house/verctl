use ctl_core::prelude::{Document, Fields, Notice, NoticeLevel, Outcome, Present, Table};
use ctl_core::shell::Script;
use serde::Serialize;
use verctl::{
    assets, ci, first_publish, gate, packslip, publish, registry_check, semver_check, stop,
    trust_check, versions,
};

mod registry;
mod summary;

use registry::{registry_details, registry_summary, trust_details, trust_summary};
pub(super) use summary::write_release_summary;

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Report {
    Instructions(InstructionsReport),
    Check(CheckReport),
    Status(StatusReport),
    Version(VersionReport),
    Release(ReleaseReport),
    Crates(CratesReport),
    Render(RenderReport),
    Assets(AssetsReport),
    Vendored(VendoredReport),
    Packslip(PackslipReport),
    Ci(CiReport),
    Semver(SemverReport),
    Script(Script),
}

impl Present for Report {
    fn present(&self) -> Document {
        match self {
            Self::Instructions(report) => report.present(),
            Self::Check(report) => report.present(),
            Self::Status(report) => report.present(),
            Self::Version(report) => report.present(),
            Self::Release(report) => report.present(),
            Self::Crates(report) => report.present(),
            Self::Render(report) => report.present(),
            Self::Assets(report) => report.present(),
            Self::Vendored(report) => report.present(),
            Self::Packslip(report) => report.present(),
            Self::Ci(report) => report.present(),
            Self::Semver(report) => report.present(),
            Self::Script(report) => report.present(),
        }
    }

    fn outcome(&self) -> Outcome {
        match self {
            Self::Check(report) => report.outcome(),
            Self::Release(report) => report.outcome(),
            Self::Crates(report) => report.outcome(),
            Self::Instructions(_)
            | Self::Status(_)
            | Self::Version(_)
            | Self::Render(_)
            | Self::Assets(_)
            | Self::Vendored(_)
            | Self::Packslip(_)
            | Self::Ci(_)
            | Self::Semver(_)
            | Self::Script(_) => Outcome::Success,
        }
    }
}

#[derive(Serialize)]
pub(super) struct SemverReport {
    pub(super) crates: Vec<semver_check::Row>,
}

impl Present for SemverReport {
    fn present(&self) -> Document {
        if self.crates.is_empty() {
            return Document::new().fields(Fields::new().row("no-op", "no crates.io crate"));
        }
        let table = self.crates.iter().fold(
            Table::new(vec!["name", "version", "baseline", "semver"]).id_column(0),
            |table, line| {
                let decision = match line.decision {
                    semver_check::Decision::Passed => "passed",
                    semver_check::Decision::Failed => "failed",
                    semver_check::Decision::MinorPending => "skipped: minor fragment",
                    semver_check::Decision::BreakingPatch => "skipped: patch! fragment",
                    semver_check::Decision::VersionMoved => "skipped: minor moved",
                    semver_check::Decision::Unpublished => "skipped: unpublished",
                };
                table.row(vec![
                    line.name.clone(),
                    line.version.clone(),
                    line.baseline.clone().unwrap_or_else(|| "-".into()),
                    decision.to_owned(),
                ])
            },
        );
        Document::new().table(table)
    }
}

#[derive(Serialize)]
pub(super) struct InstructionsReport {
    instructions: String,
}

impl InstructionsReport {
    pub(super) fn new(instructions: &str) -> Self {
        Self {
            instructions: instructions.to_owned(),
        }
    }
}

impl Present for InstructionsReport {
    fn present(&self) -> Document {
        Document::new().verbatim(self.instructions.clone())
    }
}

/// What `check` found: one result per check that ran, in the order
/// `cli::Check` declares them.
#[derive(Serialize)]
pub(super) struct CheckReport {
    pub(super) checks: Vec<CheckResult>,
}

/// The result of one check that finished. A check that cannot finish fails
/// the run with its own error, so it has no result here.
#[derive(Serialize)]
#[serde(tag = "check", rename_all = "kebab-case")]
pub(super) enum CheckResult {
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
        if failed {
            Outcome::Error
        } else {
            Outcome::Success
        }
    }
}

/// `document` with one warning per notice and one error per failure.
fn with_findings(document: Document, notices: &[String], failures: &[String]) -> Document {
    failures
        .iter()
        .fold(with_warnings(document, notices), |document, failure| {
            document.notice(Notice::new(NoticeLevel::Error, failure.clone()))
        })
}

#[derive(Serialize)]
pub(super) struct VersionCheckReport {
    pub(super) skip: Option<String>,
    pub(super) rows: Vec<versions::Row>,
    /// The rules skipped because the config at the merge-base does not load.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) notices: Vec<String>,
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
            Table::new(["name", "default", "local"]).id_column(0),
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

#[derive(Serialize)]
pub(super) struct StatusReport {
    pub(super) pending: usize,
    pub(super) max: String,
    pub(super) fragments: Vec<StatusFragment>,
    /// The asset plan: the packages' when they declare targets, a vendored
    /// set's under `--vendored`, and `null` when there is none.
    pub(super) assets: Option<StatusAssets>,
    /// Every package whose release at HEAD is incomplete. `null` means not
    /// checked, never nothing pending; `unreleased_unchecked` shows why.
    pub(super) unreleased: Option<Vec<ReleaseRow>>,
    /// Why `unreleased` was not checked, or `null` when it was.
    pub(super) unreleased_unchecked: Option<Unchecked>,
    /// Every release whose registries list some, but not all, of its
    /// uploads. `null` when `unreleased` was not checked.
    pub(super) partial: Option<Vec<PartialRow>>,
    /// How far the default branch's rules enforce the release gate.
    pub(super) enforcement: gate::Enforcement,
    /// One warning per published, immutable Release that lacks declared
    /// assets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) notices: Vec<String>,
}

/// A release whose registries list some, but not all, of its uploads, and
/// why the last run stopped, as its draft records it.
#[derive(Serialize)]
pub(super) struct PartialRow {
    pub(super) tag: String,
    /// `null` when a registry lookup failed, so the live uploads were not
    /// counted.
    pub(super) live: Option<usize>,
    pub(super) total: usize,
    /// What the uploads are, plural, such as `crates`.
    pub(super) noun: String,
    /// The draft's stop record: `absent`, `read` with its fields, or
    /// `unreadable`.
    pub(super) stop: stop::Record,
}

impl PartialRow {
    /// One `partial` row, and one `stopped` row when the draft contains a stop
    /// record.
    fn rows(&self, fields: Fields) -> Fields {
        let count = self.live.map_or_else(
            || {
                format!(
                    "{total} {noun}, live ones not counted (a registry lookup failed)",
                    total = self.total,
                    noun = self.noun
                )
            },
            |live| {
                format!(
                    "{live} of {total} {noun} live",
                    total = self.total,
                    noun = self.noun
                )
            },
        );
        let fields = fields.row(
            "partial",
            format!("{tag}: partially published: {count}", tag = self.tag),
        );
        match &self.stop {
            stop::Record::Absent => fields,
            stop::Record::Read(stopped) => {
                let resume = stopped
                    .retry_after
                    .as_ref()
                    .map_or_else(String::new, |time| format!(", resume after {time}"));
                fields.row(
                    "stopped",
                    format!(
                        "{package} {version}: {cause}{resume} (as the last run reported)",
                        package = stopped.package,
                        version = stopped.version,
                        cause = stopped.cause
                    ),
                )
            }
            stop::Record::Unreadable => fields.row("stopped", "stop record unreadable"),
        }
    }
}

/// `document` with one warning per notice.
fn with_warnings(document: Document, notices: &[String]) -> Document {
    notices.iter().fold(document, |document, notice| {
        document.notice(Notice::new(NoticeLevel::Warning, notice.clone()))
    })
}

/// Why `status` did not check for incomplete releases. The human view
/// shows the top-level message, which fits on one line. JSON contains the whole
/// error chain, so the cause stays available to automation.
#[derive(Clone, Serialize)]
#[serde(into = "String")]
pub(super) struct Unchecked {
    summary: String,
    chain: String,
}

impl Unchecked {
    /// No token was set, so no request reached GitHub.
    pub(super) fn missing_token() -> Self {
        let reason = "no GITHUB_TOKEN or GH_TOKEN".to_owned();
        Self {
            summary: reason.clone(),
            chain: reason,
        }
    }

    /// `--vendored` plans a set, which reads no package, so no release lookup
    /// ran.
    pub(super) fn vendored() -> Self {
        let reason = "a vendored plan reads no packages".to_owned();
        Self {
            summary: reason.clone(),
            chain: reason,
        }
    }

    /// The check ran and failed with `error`.
    pub(super) fn failed(error: &anyhow::Error) -> Self {
        Self {
            summary: error.to_string(),
            chain: format!("{error:#}"),
        }
    }
}

impl From<Unchecked> for String {
    fn from(unchecked: Unchecked) -> Self {
        unchecked.chain
    }
}

/// The asset plan `status` shows.
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum StatusAssets {
    Packages(assets::AssetsPlan),
    Vendored(assets::VendoredPlan),
}

impl StatusAssets {
    fn table(&self) -> Table {
        let rows: Vec<[String; 3]> = match self {
            Self::Packages(plan) => plan
                .matrix
                .include
                .iter()
                .map(|row| [row.id.clone(), row.labels.join(", "), row.asset.clone()])
                .collect(),
            Self::Vendored(plan) => plan
                .targets
                .iter()
                .map(|target| {
                    [
                        target.id.clone(),
                        target.labels.join(", "),
                        target.asset.clone(),
                    ]
                })
                .collect(),
        };
        rows.into_iter().fold(
            Table::new(["target", "runs-on", "asset"]).token_column(0),
            Table::row,
        )
    }

    fn fields(&self, fields: Fields) -> Fields {
        match self {
            Self::Packages(plan) => fields.row("tag", plan.tag.clone()),
            Self::Vendored(plan) => fields
                .row("vendored", plan.name.clone())
                .row("version", plan.version.clone())
                .row("tag", plan.tag.clone()),
        }
    }
}

#[derive(Serialize)]
pub(super) struct StatusFragment {
    pub(super) file: String,
    pub(super) max: String,
    pub(super) packages: Vec<StatusPackage>,
}

#[derive(Serialize)]
pub(super) struct StatusPackage {
    pub(super) name: String,
    pub(super) bump: String,
}

impl Present for StatusReport {
    fn present(&self) -> Document {
        let mut document = Document::new();
        if self.pending > 0 {
            document = document.table(self.fragments.iter().fold(
                Table::new(["file", "package", "bump"]).id_column(1),
                |table, fragment| {
                    fragment.packages.iter().fold(table, |table, package| {
                        table.row([
                            fragment.file.clone(),
                            package.name.clone(),
                            package.bump.clone(),
                        ])
                    })
                },
            ));
        }
        if let Some(assets) = &self.assets {
            document = document.table(assets.table());
        }
        if let Some(rows) = &self.unreleased
            && !rows.is_empty()
        {
            document = document.table(release_rows(rows));
        }
        let mut fields = Fields::new().row("pending", self.pending.to_string());
        if self.pending > 0 {
            fields = fields.row("max", self.max.clone());
        }
        fields = match &self.assets {
            Some(assets) => assets.fields(fields),
            None => fields.row("assets", "none"),
        };
        fields = match (&self.unreleased, &self.unreleased_unchecked) {
            (Some(rows), _) => fields.row("unreleased", rows.len().to_string()),
            (None, reason) => fields.row(
                "unreleased",
                format!(
                    "not checked ({})",
                    reason
                        .as_ref()
                        .map_or("unknown", |reason| reason.summary.as_str())
                ),
            ),
        };
        for partial in self.partial.iter().flatten() {
            fields = partial.rows(fields);
        }
        fields = fields.row("enforcement", self.enforcement.label());
        if let Some(gap) = self.enforcement.gap() {
            fields = fields.row("gate", gap);
        }
        with_warnings(document.fields(fields), &self.notices)
    }
}

#[derive(Clone, Serialize)]
pub(super) struct VersionReport {
    pub(super) bumps: Vec<VersionBump>,
    pub(super) changelog: String,
    pub(super) consume: Vec<String>,
    pub(super) pins: Vec<String>,
    pub(super) pr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) closed_pr: Option<String>,
    pub(super) after: Vec<String>,
    pub(super) dry_run: bool,
}

#[derive(Clone, Serialize)]
pub(super) struct VersionBump {
    pub(super) name: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) bump: String,
}

impl Present for VersionReport {
    fn present(&self) -> Document {
        let no_version_change = self.bumps.is_empty()
            && self.changelog.trim().is_empty()
            && self.consume.is_empty()
            && self.pins.is_empty()
            && self.after.is_empty()
            && self.closed_pr.is_none()
            && self.pr.as_deref().is_none_or(|pr| pr == "no-op");
        if no_version_change {
            let mut fields = Fields::new().row("no-op", "no version-changing fragments");
            if self.dry_run {
                fields = fields.row("dry-run", "nothing written");
            }
            return Document::new().fields(fields);
        }
        let mut document = Document::new();
        if !self.bumps.is_empty() {
            let table = self.bumps.iter().fold(
                Table::new(["name", "from", "to", "bump"]).id_column(0),
                |table, bump| {
                    table.row([
                        bump.name.clone(),
                        bump.from.clone(),
                        bump.to.clone(),
                        bump.bump.clone(),
                    ])
                },
            );
            document = document.table(table);
        }
        if !self.changelog.trim().is_empty() {
            document = document.paragraph(self.changelog.trim_end().to_owned());
        }
        let mut fields = Fields::new();
        for file in &self.consume {
            fields = fields.row("consume", file.clone());
        }
        for file in &self.pins {
            fields = fields.row("pin", file.clone());
        }
        if let Some(pr) = &self.pr {
            fields = fields.row("pr", pr.clone());
        }
        if let Some(closed) = &self.closed_pr {
            fields = fields.row("closed", closed.clone());
        }
        for command in &self.after {
            fields = fields.row("after", command.clone());
        }
        if self.dry_run {
            fields = fields.row("dry-run", "nothing written");
        }
        if fields.is_empty() {
            document
        } else {
            document.fields(fields)
        }
    }
}

#[derive(Serialize)]
pub(super) struct ReleaseReport {
    pub(super) outcome: publish::Outcome,
    pub(super) packages: Vec<publish::Row>,
    pub(super) releases: Vec<String>,
    /// The proofs the operator allowed this run to go past.
    pub(super) allowed: Vec<publish::Exemption>,
    pub(super) dry_run: bool,
    /// One warning per published, immutable Release that lacks declared
    /// assets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) notices: Vec<String>,
    /// What the release proof found beyond a pass.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) proof: Vec<registry_check::ProofRow>,
    /// The trusted publisher entries `release bootstrap` added to the crates
    /// the release created.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) trust: Vec<first_publish::Row>,
    /// The crates missing from crates.io when `--stage-missing` staged the
    /// draft Release to await first-publish bootstrap.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) awaiting_bootstrap: Vec<String>,
}

impl ReleaseReport {
    /// One `skipped` row per check of the release proof that did not run.
    fn skipped_rows(&self, fields: Fields) -> Fields {
        self.proof.iter().fold(fields, |fields, row| match row {
            registry_check::ProofRow::Skipped { check, variable } => {
                fields.row("skipped", format!("{}, {variable} is unset", check.name()))
            }
            registry_check::ProofRow::Failed {
                check: _,
                message: _,
            }
            | registry_check::ProofRow::Notice {
                check: _,
                message: _,
            } => fields,
        })
    }

    /// `document` with one warning per notice, the release's and the
    /// proof's, and one error per failure of the proof.
    fn with_proof(&self, document: Document) -> Document {
        let mut notices = self.notices.clone();
        let mut failures = trust_failures(&self.trust);
        for row in &self.proof {
            match row {
                registry_check::ProofRow::Failed { check, message } => {
                    failures.push(format!("{}: {message}", check.name()));
                }
                registry_check::ProofRow::Notice { check, message } => {
                    notices.push(format!("{}: {message}", check.name()));
                }
                registry_check::ProofRow::Skipped {
                    check: _,
                    variable: _,
                } => {}
            }
        }
        with_findings(document, &notices, &failures)
    }

    /// One `allowed` row per proof the run went past. The log of such a run
    /// shows each one.
    fn allowed_rows(&self, fields: Fields) -> Fields {
        self.allowed.iter().fold(fields, |fields, allowed| {
            fields.row(
                "allowed",
                format!("{}: {}", allowed.check.name(), allowed.reason),
            )
        })
    }
}

/// A package whose release HEAD still has to make.
#[derive(Serialize)]
pub(super) struct ReleaseRow {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) commit: String,
}

fn release_rows(rows: &[ReleaseRow]) -> Table {
    rows.iter().fold(
        Table::new(vec!["name", "version", "commit"]).id_column(0),
        |table, row| {
            table.row(vec![
                row.name.clone(),
                row.version.clone(),
                row.commit.clone(),
            ])
        },
    )
}

impl Present for ReleaseReport {
    fn present(&self) -> Document {
        match self.outcome {
            publish::Outcome::NothingToRelease => {
                return with_warnings(
                    Document::new().fields(
                        self.allowed_rows(Fields::new().row("outcome", "nothing to release")),
                    ),
                    &self.notices,
                );
            }
            publish::Outcome::AwaitingBootstrap => {
                let mut fields = Fields::new().row("outcome", "awaiting bootstrap");
                for release in &self.releases {
                    fields = fields.row("draft", release.clone());
                }
                for crate_name in &self.awaiting_bootstrap {
                    fields = fields.row("bootstrap", crate_name.clone());
                }
                fields = fields.row("next", "verctl release bootstrap");
                if self.dry_run {
                    fields = fields.row("dry-run", "nothing staged");
                }
                let fields = self.skipped_rows(self.allowed_rows(fields));
                return self.with_proof(Document::new().fields(fields));
            }
            publish::Outcome::Released | publish::Outcome::DeferredToOidc => {}
        }
        if self.packages.is_empty() && self.releases.is_empty() {
            return with_warnings(
                Document::new().fields(Fields::new().row("no-op", "nothing to publish")),
                &self.notices,
            );
        }
        let with_notes = self.packages.iter().any(|entry| entry.note.is_some());
        let headers = if with_notes {
            vec!["name", "version", "via", "note"]
        } else {
            vec!["name", "version", "via"]
        };
        let table = self
            .packages
            .iter()
            .fold(Table::new(headers).id_column(0), |table, entry| {
                let mut row = vec![entry.name.clone(), entry.version.clone(), entry.via.clone()];
                if with_notes {
                    row.push(entry.note.clone().unwrap_or_default());
                }
                table.row(row)
            });
        let mut fields = Fields::new();
        let release_label = if self.outcome == publish::Outcome::DeferredToOidc {
            fields = fields.row("outcome", "deferred to OIDC");
            "draft"
        } else {
            "release"
        };
        for release in &self.releases {
            fields = fields.row(release_label, release.clone());
        }
        if self.dry_run {
            fields = fields.row("dry-run", "nothing published");
        }
        let fields = self.skipped_rows(self.allowed_rows(fields));
        let mut document = Document::new();
        if !self.packages.is_empty() {
            document = document.table(table);
        }
        if !self.trust.is_empty() {
            document = document.table(trust_table(&self.trust));
        }
        if fields.is_empty() {
            self.with_proof(document)
        } else {
            self.with_proof(document.fields(fields))
        }
    }

    /// An error when the proof of a dry run failed, after the plan is shown.
    /// `release` itself stops with an error before it reports.
    fn outcome(&self) -> Outcome {
        if self.proof.iter().any(|row| {
            matches!(
                row,
                registry_check::ProofRow::Failed {
                    check: _,
                    message: _
                }
            )
        }) || self.trust.iter().any(|row| row.failure().is_some())
        {
            Outcome::Error
        } else {
            Outcome::Success
        }
    }
}

/// What `release trust` did: one row per crate.
#[derive(Serialize)]
pub(super) struct CratesReport {
    pub(super) crates: Vec<first_publish::Row>,
}

/// The table of trusted publisher rows, one per crate.
fn trust_table(rows: &[first_publish::Row]) -> Table {
    rows.iter().fold(
        Table::new(vec!["name", "state"]).id_column(0),
        |table, row| table.row(vec![row.name.clone(), row.state.label().to_owned()]),
    )
}

/// One error per failed row.
fn trust_failures(rows: &[first_publish::Row]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| row.failure().map(str::to_owned))
        .collect()
}

impl Present for CratesReport {
    /// A table of the rows, then one error per failed row.
    fn present(&self) -> Document {
        if self.crates.is_empty() {
            return Document::new().fields(Fields::new().row("no-op", "no crate to handle"));
        }
        with_findings(
            Document::new().table(trust_table(&self.crates)),
            &[],
            &trust_failures(&self.crates),
        )
    }

    /// An error when any row failed, after every row is shown.
    fn outcome(&self) -> Outcome {
        if self.crates.iter().any(|row| row.failure().is_some()) {
            Outcome::Error
        } else {
            Outcome::Success
        }
    }
}

#[derive(Serialize)]
pub(super) struct RenderReport {
    pub(super) files: Vec<String>,
}

impl Present for RenderReport {
    fn present(&self) -> Document {
        if self.files.is_empty() {
            return Document::new().fields(Fields::new().row("files", "none"));
        }
        let fields = self.files.iter().fold(Fields::new(), |fields, file| {
            fields.row("file", file.clone())
        });
        Document::new().fields(fields)
    }
}

#[derive(Serialize)]
pub(super) struct AssetsReport {
    #[serde(flatten)]
    pub(super) plan: assets::AssetsPlan,
    pub(super) tarball: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prebuilt: Option<String>,
}

impl Present for AssetsReport {
    fn present(&self) -> Document {
        if !self.plan.has_assets {
            return Document::new()
                .fields(Fields::new().row("assets", "none (library or one host build is enough)"));
        }
        let table = self.plan.matrix.include.iter().fold(
            Table::new(["target", "runs-on", "asset"]).token_column(0),
            |table, row| table.row([row.id.clone(), self.plan.runs_on(row), row.asset.clone()]),
        );
        let mut fields = Fields::new().row("tag", self.plan.tag.clone());
        if let Some(path) = &self.tarball {
            fields = fields.row("tarball", path.clone());
        }
        if let Some(path) = &self.prebuilt {
            fields = fields.row("prebuilt", path.clone());
        }
        Document::new().table(table).fields(fields)
    }
}

#[derive(Serialize)]
pub(super) struct PackslipReport {
    #[serde(flatten)]
    pub(super) signed: packslip::Signed,
}

impl Present for PackslipReport {
    /// The tarballs the packslip lists, then the bundle written.
    fn present(&self) -> Document {
        let table = self.signed.artifacts.iter().fold(
            Table::new(["tarball", "from", "sha256"]).token_column(0),
            |table, artifact| {
                table.row([
                    artifact.name.clone(),
                    artifact.source.label().to_owned(),
                    artifact.sha256.clone(),
                ])
            },
        );
        Document::new()
            .table(table)
            .fields(Fields::new().row("bundle", self.signed.bundle.clone()))
    }
}

#[derive(Serialize)]
pub(super) struct VendoredReport {
    #[serde(flatten)]
    pub(super) plan: assets::VendoredPlan,
    pub(super) archive: Option<String>,
    pub(super) uploaded: Option<assets::VendoredUpload>,
}

impl Present for VendoredReport {
    fn present(&self) -> Document {
        let table = self.plan.targets.iter().fold(
            Table::new(["target", "runs-on", "asset"]).token_column(0),
            |table, target| {
                table.row([
                    target.id.clone(),
                    target.labels.join(", "),
                    target.asset.clone(),
                ])
            },
        );
        let mut fields = Fields::new()
            .row("vendored", self.plan.name.clone())
            .row("version", self.plan.version.clone())
            .row("tag", self.plan.tag.clone());
        if let Some(path) = &self.archive {
            fields = fields.row("archive", path.clone());
        }
        if let Some(uploaded) = &self.uploaded {
            fields = fields
                .row("release", uploaded.release.clone())
                .row("upload", uploaded.archive.clone())
                .row("checksum", uploaded.checksum.clone());
        }
        Document::new().table(table).fields(fields)
    }
}

#[derive(Serialize)]
pub(super) struct CiReport {
    #[serde(flatten)]
    pub(super) plan: ci::CiPlan,
}

impl Present for CiReport {
    fn present(&self) -> Document {
        let table = self.plan.matrix.include.iter().fold(
            Table::new(["check", "runs-on"]).token_column(0),
            |table, job| table.row([job.name.clone(), job.labels.join(", ")]),
        );
        Document::new().table(table)
    }
}

#[cfg(test)]
mod tests;
