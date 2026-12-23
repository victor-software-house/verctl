use ctl_core::prelude::{Column, Document, Fields, Outcome, Present, Table};
use serde::Serialize;
use verctl::{assets, first_publish, packslip, publish, registry_check, steps};

use super::{with_findings, with_warnings};

#[derive(Serialize)]
pub(crate) struct ReleaseReport {
    pub(crate) outcome: publish::Outcome,
    pub(crate) packages: Vec<publish::Row>,
    pub(crate) releases: Vec<String>,
    /// The proofs the operator allowed this run to go past.
    pub(crate) allowed: Vec<publish::Exemption>,
    pub(crate) dry_run: bool,
    /// One warning per published, immutable Release that lacks declared
    /// assets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
    /// What the release proof found beyond a pass.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) proof: Vec<registry_check::ProofRow>,
    /// The trusted publisher entries `release bootstrap` added to the crates
    /// the release created.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) trust: Vec<first_publish::Row>,
    /// The crates missing from crates.io when `--stage-missing` staged the
    /// draft Release to await first-publish bootstrap.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) awaiting_bootstrap: Vec<String>,
    /// Lifecycle steps evaluated during this release (`verify` and `released`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) steps: Vec<steps::StepRow>,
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
    /// One `step` row per evaluated lifecycle step (`<name>: <ran|already>`).
    fn step_rows(&self, fields: Fields) -> Fields {
        self.steps.iter().fold(fields, |fields, row| {
            let value = row.package.as_deref().map_or_else(
                || format!("{}: {}", row.name, row.outcome.label()),
                |package| format!("{package}/{}: {}", row.name, row.outcome.label()),
            );
            fields.row("step", value)
        })
    }
}

impl Present for ReleaseReport {
    fn present(&self) -> Document {
        match self.outcome {
            publish::Outcome::NothingToRelease => {
                return with_warnings(
                    Document::new().fields(self.step_rows(
                        self.allowed_rows(Fields::new().row("outcome", "nothing to release")),
                    )),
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
                let fields = self.step_rows(self.skipped_rows(self.allowed_rows(fields)));
                let mut document = Document::new();
                if !self.packages.is_empty() {
                    document = document.table(packages_table(&self.packages));
                }
                return self.with_proof(document.fields(fields));
            }
            publish::Outcome::Released | publish::Outcome::DeferredToOidc => {}
        }
        if self.packages.is_empty() && self.releases.is_empty() {
            return with_warnings(
                Document::new().fields(Fields::new().row("no-op", "nothing to publish")),
                &self.notices,
            );
        }
        let table = packages_table(&self.packages);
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
        let fields = self.step_rows(self.skipped_rows(self.allowed_rows(fields)));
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

/// The packages table for `ReleaseReport`, adding the `note` column only when
/// at least one row has a note.
fn packages_table(packages: &[publish::Row]) -> Table {
    if packages.iter().any(|entry| entry.note.is_some()) {
        packages
            .iter()
            .fold(
                Table::new([
                    Column::id("name"),
                    Column::text("version"),
                    Column::text("via"),
                    Column::text("note"),
                ]),
                |table, entry| {
                    table.row([
                        entry.name.clone(),
                        entry.version.clone(),
                        entry.via.clone(),
                        entry.note.clone().unwrap_or_default(),
                    ])
                },
            )
            .build()
    } else {
        packages
            .iter()
            .fold(
                Table::new([
                    Column::id("name"),
                    Column::text("version"),
                    Column::text("via"),
                ]),
                |table, entry| {
                    table.row([entry.name.clone(), entry.version.clone(), entry.via.clone()])
                },
            )
            .build()
    }
}

/// What `release trust` did: one row per crate.
#[derive(Serialize)]
pub(crate) struct CratesReport {
    pub(crate) crates: Vec<first_publish::Row>,
}

/// The table of trusted publisher rows, one per crate.
fn trust_table(rows: &[first_publish::Row]) -> Table {
    rows.iter()
        .fold(
            Table::new([Column::id("name"), Column::text("state")]),
            |table, row| table.row([row.name.clone(), row.state.label().to_owned()]),
        )
        .build()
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
pub(crate) struct AssetsReport {
    #[serde(flatten)]
    pub(crate) plan: assets::AssetsPlan,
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
                Document::new().fields(
                    Fields::new().row("assets", "none (library or one host build is enough)"),
                ),
                &self.notices,
            );
        }
        let table = self.plan.matrix.include.iter().fold(
            Table::new([
                Column::code("target"),
                Column::text("runs-on"),
                Column::text("asset"),
            ]),
            |table, row| {
                let outputs = self.plan.outputs_of(&row.id);
                let display_asset =
                    if outputs.is_empty() { row.asset.clone() } else { outputs.join(", ") };
                table.row([row.id.clone(), self.plan.runs_on(row), display_asset])
            },
        );
        let mut fields = Fields::new().row("tag", self.plan.tag.clone());
        if let Some(path) = &self.tarball {
            fields = fields.row("tarball", path.clone());
        }
        if let Some(path) = &self.prebuilt {
            fields = fields.row("prebuilt", path.clone());
        }
        with_warnings(Document::new().table(table).fields(fields), &self.notices)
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
        let table = self.signed.artifacts.iter().fold(
            Table::new([
                Column::code("tarball"),
                Column::text("from"),
                Column::text("sha256"),
            ]),
            |table, artifact| {
                table.row([
                    artifact.name.clone(),
                    artifact.source.label().to_owned(),
                    artifact.sha256.clone(),
                ])
            },
        );
        with_warnings(
            Document::new()
                .table(table)
                .fields(Fields::new().row("bundle", self.signed.bundle.clone())),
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
        let table = self.plan.targets.iter().fold(
            Table::new([
                Column::code("target"),
                Column::text("runs-on"),
                Column::text("asset"),
            ]),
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
        with_warnings(Document::new().table(table).fields(fields), &self.notices)
    }
}
