use ctl_core::prelude::{Column, Document, Fields, Present, Table, TableBuilder};
use serde::Serialize;
use verctl::{
    assets::{self, AssetsPlan},
    gate, pending,
    stop::Record,
};

use super::with_warnings;

#[derive(Serialize)]
pub(crate) struct StatusReport {
    pub(crate) pending: usize,
    pub(crate) max: String,
    pub(crate) fragments: Vec<StatusFragment>,
    /// The asset plan: the packages' when they declare targets, a vendored
    /// set's under `--vendored`, and `null` when there is none.
    pub(crate) assets: Option<StatusAssets>,
    /// What `status` found about the releases HEAD still has to make.
    #[serde(flatten)]
    pub(crate) unreleased: PendingReleases,
    /// How far the default branch's rules enforce the release gate.
    pub(crate) enforcement: gate::Enforcement,
    /// One warning per published, immutable Release that lacks declared
    /// assets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

/// What `status` found about the releases HEAD still has to make.
#[derive(Serialize)]
pub(crate) struct PendingReleases {
    /// Every package whose release at HEAD is incomplete. `null` means not
    /// checked, never nothing pending; `unreleased_unchecked` shows why.
    pub(crate) unreleased: Option<Vec<ReleaseRow>>,
    /// Why `unreleased` was not checked, or `null` when it was.
    pub(crate) unreleased_unchecked: Option<Unchecked>,
    /// Every release whose registries list some, but not all, of its
    /// uploads. `null` when `unreleased` was not checked.
    pub(crate) partial: Option<Vec<PartialRow>>,
}

impl PendingReleases {
    pub(crate) fn unchecked(reason: Unchecked) -> Self {
        Self {
            unreleased: None,
            unreleased_unchecked: Some(reason),
            partial: None,
        }
    }
}

/// A release whose registries list some, but not all, of its uploads, and
/// why the last run stopped, as its draft records it.
#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct PartialRow(pub(crate) pending::Partial);

impl PartialRow {
    /// One `partial` row, and one `stopped` row when the draft contains a stop
    /// record.
    fn rows(&self, fields: Fields) -> Fields {
        let count = self.0.live.map_or_else(
            || {
                format!(
                    "{total} {noun}, live ones not counted (a registry lookup failed)",
                    total = self.0.total,
                    noun = self.0.noun
                )
            },
            |live| {
                format!(
                    "{live} of {total} {noun} live",
                    total = self.0.total,
                    noun = self.0.noun
                )
            },
        );
        let fields = fields.row(
            "partial",
            format!("{tag}: partially published: {count}", tag = self.0.tag),
        );
        match &self.0.stop {
            Record::Absent => fields,
            Record::Read(stopped) => {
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
            Record::Unreadable => fields.row("stopped", "stop record unreadable"),
        }
    }
}

/// Why `status` did not check for incomplete releases. The human view
/// shows the top-level message, which fits on one line. JSON contains the whole
/// error chain, so the cause stays available to automation.
#[derive(Clone, Serialize)]
#[serde(into = "String")]
pub(crate) struct Unchecked {
    summary: String,
    chain: String,
}

impl Unchecked {
    /// No token was set, so no request reached GitHub.
    pub(crate) fn missing_token() -> Self {
        let reason = "no GITHUB_TOKEN or GH_TOKEN".to_owned();
        Self {
            summary: reason.clone(),
            chain: reason,
        }
    }

    /// `--vendored` plans a set, which reads no package, so no release lookup
    /// ran.
    pub(crate) fn vendored() -> Self {
        let reason = "a vendored plan reads no packages".to_owned();
        Self {
            summary: reason.clone(),
            chain: reason,
        }
    }

    /// The check ran and failed with `error`.
    pub(crate) fn failed(error: &anyhow::Error) -> Self {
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
pub(crate) enum StatusAssets {
    Packages(AssetsPlan),
    Vendored(assets::VendoredPlan),
}

impl StatusAssets {
    fn table(&self) -> Table {
        let rows: Vec<[String; 3]> = match self {
            Self::Packages(plan) => plan
                .matrix
                .include
                .iter()
                .map(|row| {
                    let outputs = plan.outputs_of(&row.id);
                    let display_asset =
                        if outputs.is_empty() { row.asset.clone() } else { outputs.join(", ") };
                    [row.id.clone(), plan.runs_on(row), display_asset]
                })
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
        rows.into_iter()
            .fold(
                Table::new([
                    Column::code("target"),
                    Column::text("runs-on"),
                    Column::text("asset"),
                ]),
                TableBuilder::row,
            )
            .build()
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
pub(crate) struct StatusFragment {
    pub(crate) file: String,
    pub(crate) max: String,
    pub(crate) packages: Vec<StatusPackage>,
}

#[derive(Serialize)]
pub(crate) struct StatusPackage {
    pub(crate) name: String,
    pub(crate) bump: String,
}

impl Present for StatusReport {
    fn present(&self) -> Document {
        let mut document = Document::new();
        if self.pending > 0 {
            document = document.table(self.fragments.iter().fold(
                Table::new([
                    Column::text("file"),
                    Column::id("package"),
                    Column::text("bump"),
                ]),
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
        if let Some(rows) = &self.unreleased.unreleased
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
        fields = match (
            &self.unreleased.unreleased,
            &self.unreleased.unreleased_unchecked,
        ) {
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
        for partial in self.unreleased.partial.iter().flatten() {
            fields = partial.rows(fields);
        }
        fields = fields.row("enforcement", self.enforcement.label());
        if let Some(gap) = self.enforcement.gap() {
            fields = fields.row("gate", gap);
        }
        with_warnings(document.fields(fields), &self.notices)
    }
}

/// A package whose release HEAD still has to make.
#[derive(Serialize)]
pub(crate) struct ReleaseRow {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) commit: String,
}

fn release_rows(rows: &[ReleaseRow]) -> Table {
    rows.iter()
        .fold(
            Table::new([
                Column::id("name"),
                Column::text("version"),
                Column::text("commit"),
            ]),
            |table, row| table.row([row.name.clone(), row.version.clone(), row.commit.clone()]),
        )
        .build()
}
