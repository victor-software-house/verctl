use ctl_core::{Document, Outcome, Present, doc};
use serde::{Serialize, Serializer, ser::SerializeStruct as _};
use verctl::{
    assets::{self, AssetsPlan},
    first_publish, packslip,
    publish::{self, Outcome as PublishOutcome},
    registry_check::ProofRow,
    steps::StepRow,
};

use super::{with_findings, with_warnings};

pub(crate) struct ReleaseReport {
    pub(crate) run: publish::Run,
    pub(crate) dry_run: bool,
    /// One warning per published, immutable Release that lacks declared
    /// assets.
    pub(crate) notices: Vec<String>,
    /// The trusted publisher entries `release bootstrap` added to the crates
    /// the release created.
    pub(crate) trust: Vec<first_publish::Row>,
}

impl Serialize for ReleaseReport {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = 5;
        if !self.notices.is_empty() {
            fields += 1;
        }
        if !self.run.proof.is_empty() {
            fields += 1;
        }
        if !self.trust.is_empty() {
            fields += 1;
        }
        if !self.run.awaiting_bootstrap.is_empty() {
            fields += 1;
        }
        if !self.run.steps.is_empty() {
            fields += 1;
        }
        let mut state = serializer.serialize_struct("ReleaseReport", fields)?;
        state.serialize_field("outcome", &self.run.outcome)?;
        state.serialize_field("packages", &self.run.published.packages)?;
        state.serialize_field("releases", &self.run.published.releases)?;
        state.serialize_field("allowed", &self.run.allowed)?;
        state.serialize_field("dry_run", &self.dry_run)?;
        if !self.notices.is_empty() {
            state.serialize_field("notices", &self.notices)?;
        }
        if !self.run.proof.is_empty() {
            state.serialize_field("proof", &self.run.proof)?;
        }
        if !self.trust.is_empty() {
            state.serialize_field("trust", &self.trust)?;
        }
        if !self.run.awaiting_bootstrap.is_empty() {
            state.serialize_field("awaiting_bootstrap", &self.run.awaiting_bootstrap)?;
        }
        if !self.run.steps.is_empty() {
            state.serialize_field("steps", &self.run.steps)?;
        }
        state.end()
    }
}

impl ReleaseReport {
    /// `document` with one warning per notice, the release's and the
    /// proof's, and one error per failure of the proof.
    fn with_proof(&self, document: Document) -> Document {
        let mut notices = self.notices.clone();
        let mut failures = trust_failures(&self.trust);
        for row in &self.run.proof {
            match row {
                ProofRow::Failed { check, message } => {
                    failures.push(format!("{}: {message}", check.as_str()));
                }
                ProofRow::Notice { check, message } => {
                    notices.push(format!("{}: {message}", check.as_str()));
                }
                ProofRow::Skipped {
                    check: _,
                    variable: _,
                } => {}
            }
        }
        with_findings(document, &notices, &failures)
    }

    fn has_skipped_proofs(&self) -> bool {
        self.run.proof.iter().any(|row| {
            matches!(
                row,
                ProofRow::Skipped {
                    check: _,
                    variable: _
                }
            )
        })
    }

    fn step_display(row: &StepRow) -> String {
        row.package.as_deref().map_or_else(
            || format!("{}: {}", row.name, row.outcome.as_str()),
            |package| format!("{package}/{}: {}", row.name, row.outcome.as_str()),
        )
    }
}

impl ReleaseReport {
    fn present_nothing_to_release(&self) -> Document {
        with_warnings(
            doc! {
                fields {
                    "outcome" => "nothing to release",
                    @for allowed in &self.run.allowed {
                        "allowed" => format!("{}: {}", allowed.check.as_str(), allowed.reason),
                    }
                    @for row in &self.run.steps {
                        "step" => Self::step_display(row),
                    }
                }
            },
            &self.notices,
        )
    }

    fn present_awaiting_bootstrap(&self) -> Document {
        let packages = &self.run.published.packages;
        self.with_proof(doc! {
            @if (!packages.is_empty()) {
                (packages_table(packages))
            }
            fields {
                "outcome" => "awaiting bootstrap",
                @for release in &self.run.published.releases {
                    "draft" => release.as_str(),
                }
                @for crate_name in &self.run.awaiting_bootstrap {
                    "bootstrap" => crate_name.as_str(),
                }
                "next" => "verctl release bootstrap",
                @if (self.dry_run) {
                    "dry-run" => "nothing staged",
                }
                @for allowed in &self.run.allowed {
                    "allowed" => format!("{}: {}", allowed.check.as_str(), allowed.reason),
                }
                @for row in &self.run.proof {
                    @match row {
                        ProofRow::Skipped { check, variable } => {
                            "skipped" => format!("{}, {variable} is unset", check.as_str()),
                        }
                        ProofRow::Failed { check: _, message: _ }
                        | ProofRow::Notice { check: _, message: _ } => {}
                    }
                }
                @for row in &self.run.steps {
                    "step" => Self::step_display(row),
                }
            }
        })
    }

    fn present_published(&self) -> Document {
        let packages = &self.run.published.packages;
        let releases = &self.run.published.releases;
        if packages.is_empty() && releases.is_empty() {
            return with_warnings(
                doc! {
                    fields {
                        "no-op" => "nothing to publish",
                    }
                },
                &self.notices,
            );
        }
        let deferred = self.run.outcome == PublishOutcome::DeferredToOidc;
        let release_label = if deferred { "draft" } else { "release" };
        let has_fields = deferred
            || !releases.is_empty()
            || self.dry_run
            || !self.run.allowed.is_empty()
            || self.has_skipped_proofs()
            || !self.run.steps.is_empty();
        self.with_proof(doc! {
            @if (!packages.is_empty()) {
                (packages_table(packages))
            }
            @if (!self.trust.is_empty()) {
                (trust_table(&self.trust))
            }
            @if (has_fields) {
                fields {
                    @if (deferred) {
                        "outcome" => "deferred to OIDC",
                    }
                    @for release in releases {
                        release_label => release.as_str(),
                    }
                    @if (self.dry_run) {
                        "dry-run" => "nothing published",
                    }
                    @for allowed in &self.run.allowed {
                        "allowed" => format!("{}: {}", allowed.check.as_str(), allowed.reason),
                    }
                    @for row in &self.run.proof {
                        @match row {
                            ProofRow::Skipped { check, variable } => {
                                "skipped" => format!("{}, {variable} is unset", check.as_str()),
                            }
                            ProofRow::Failed { check: _, message: _ }
                            | ProofRow::Notice { check: _, message: _ } => {}
                        }
                    }
                    @for row in &self.run.steps {
                        "step" => Self::step_display(row),
                    }
                }
            }
        })
    }
}

impl Present for ReleaseReport {
    fn present(&self) -> Document {
        match self.run.outcome {
            PublishOutcome::NothingToRelease => self.present_nothing_to_release(),
            PublishOutcome::AwaitingBootstrap => self.present_awaiting_bootstrap(),
            PublishOutcome::Released | PublishOutcome::DeferredToOidc => self.present_published(),
        }
    }

    /// An error when the proof of a dry run failed, after the plan is shown.
    /// `release` itself stops with an error before it reports.
    fn outcome(&self) -> Outcome {
        if self.run.proof.iter().any(|row| {
            matches!(
                row,
                ProofRow::Failed {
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

/// The packages table for `ReleaseReport`, adding the `note` column only when
/// at least one row has a note.
fn packages_table(packages: &[publish::Row]) -> Document {
    doc! {
        @if (packages.iter().any(|entry| entry.note.is_some())) {
            table {
                head { id("name"), "version", "via", "note" }
                @for entry in packages {
                    row {
                        entry.name.as_str(),
                        entry.version.as_str(),
                        entry.via.as_str(),
                        entry.note.as_deref().unwrap_or(""),
                    }
                }
            }
        } else {
            table {
                head { id("name"), "version", "via" }
                @for entry in packages {
                    row {
                        entry.name.as_str(),
                        entry.version.as_str(),
                        entry.via.as_str(),
                    }
                }
            }
        }
    }
}

/// What `release trust` did: one row per crate.
#[derive(Serialize)]
pub(crate) struct CratesReport {
    pub(crate) crates: Vec<first_publish::Row>,
}

/// The table of trusted publisher rows, one per crate.
fn trust_table(rows: &[first_publish::Row]) -> Document {
    doc! {
        table {
            head { id("name"), "state" }
            @for row in rows {
                row { row.name.as_str(), row.state.label() }
            }
        }
    }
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
            return doc! {
                fields {
                    "no-op" => "no crate to handle",
                }
            };
        }
        with_findings(
            trust_table(&self.crates),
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
pub(crate) struct AssetsReport {
    #[serde(flatten)]
    pub(crate) plan: AssetsPlan,
    pub(crate) tarball: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) prebuilt: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

impl Present for AssetsReport {
    fn present(&self) -> Document {
        if !self.plan.has_assets {
            return with_warnings(
                doc! {
                    fields {
                        "assets" => "none (library or one host build is enough)",
                    }
                },
                &self.notices,
            );
        }
        let rows: Vec<(&str, String, String)> = self
            .plan
            .matrix
            .include
            .iter()
            .map(|row| {
                let outputs = self.plan.outputs_of(&row.id);
                let asset = if outputs.is_empty() { row.asset.clone() } else { outputs.join(", ") };
                (row.id.as_str(), self.plan.runs_on(row), asset)
            })
            .collect();
        with_warnings(
            doc! {
                table {
                    head { code("target"), "runs-on", "asset" }
                    @for (id, runs_on, asset) in rows {
                        row { id, runs_on, asset }
                    }
                }
                fields {
                    "tag" => self.plan.tag.as_str(),
                    @if let Some(path) = &self.tarball {
                        "tarball" => path.as_str(),
                    }
                    @if let Some(path) = &self.prebuilt {
                        "prebuilt" => path.as_str(),
                    }
                }
            },
            &self.notices,
        )
    }
}

#[derive(Serialize)]
pub(crate) struct PackslipReport {
    #[serde(flatten)]
    pub(crate) signed: packslip::Signed,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

impl Present for PackslipReport {
    /// The tarballs the packslip lists, then the bundle written.
    fn present(&self) -> Document {
        with_warnings(
            doc! {
                table {
                    head { code("tarball"), "from", "sha256" }
                    @for artifact in &self.signed.artifacts {
                        row {
                            artifact.name.as_str(),
                            artifact.source.as_str(),
                            artifact.sha256.as_str(),
                        }
                    }
                }
                fields {
                    "bundle" => self.signed.bundle.as_str(),
                }
            },
            &self.notices,
        )
    }
}

#[derive(Serialize)]
pub(crate) struct VendoredReport {
    #[serde(flatten)]
    pub(crate) plan: assets::VendoredPlan,
    pub(crate) archive: Option<String>,
    pub(crate) uploaded: Option<assets::VendoredUpload>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

impl Present for VendoredReport {
    fn present(&self) -> Document {
        with_warnings(
            doc! {
                table {
                    head { code("target"), "runs-on", "asset" }
                    @for target in &self.plan.targets {
                        row {
                            target.id.as_str(),
                            target.labels.join(", "),
                            target.asset.as_str(),
                        }
                    }
                }
                fields {
                    "vendored" => self.plan.name.as_str(),
                    "version" => self.plan.version.as_str(),
                    "tag" => self.plan.tag.as_str(),
                    @if let Some(path) = &self.archive {
                        "archive" => path.as_str(),
                    }
                    @if let Some(uploaded) = &self.uploaded {
                        "release" => uploaded.release.as_str(),
                        "upload" => uploaded.archive.as_str(),
                        "checksum" => uploaded.checksum.as_str(),
                    }
                }
            },
            &self.notices,
        )
    }
}
