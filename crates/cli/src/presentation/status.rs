use ctl_core::{Document, Present, doc};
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
    fn partial_summary(&self) -> String {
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
        format!("{tag}: partially published: {count}", tag = self.0.tag)
    }

    fn stopped_summary(&self) -> Option<String> {
        match &self.0.stop {
            Record::Absent => None,
            Record::Read(stopped) => {
                let resume = stopped
                    .retry_after
                    .as_ref()
                    .map_or_else(String::new, |time| format!(", resume after {time}"));
                Some(format!(
                    "{package} {version}: {cause}{resume} (as the last run reported)",
                    package = stopped.package,
                    version = stopped.version,
                    cause = stopped.cause
                ))
            }
            Record::Unreadable => Some("stop record unreadable".to_owned()),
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
    fn present_table(&self) -> Document {
        match self {
            Self::Packages(plan) => {
                let rows: Vec<(&str, String, String)> = plan
                    .matrix
                    .include
                    .iter()
                    .map(|row| {
                        let outputs = plan.outputs_of(&row.id);
                        let asset =
                            if outputs.is_empty() { row.asset.clone() } else { outputs.join(", ") };
                        (row.id.as_str(), plan.runs_on(row), asset)
                    })
                    .collect();
                doc! {
                    table {
                        head { code("target"), "runs-on", "asset" }
                        @for (id, runs_on, asset) in rows {
                            row { id, runs_on, asset }
                        }
                    }
                }
            }
            Self::Vendored(plan) => doc! {
                table {
                    head { code("target"), "runs-on", "asset" }
                    @for target in &plan.targets {
                        row {
                            target.id.as_str(),
                            target.labels.join(", "),
                            target.asset.as_str(),
                        }
                    }
                }
            },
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
        with_warnings(
            doc! {
                @if (self.pending > 0) {
                    table {
                        head { "file", id("package"), "bump" }
                        @for fragment in &self.fragments {
                            @for package in &fragment.packages {
                                row {
                                    fragment.file.as_str(),
                                    package.name.as_str(),
                                    package.bump.as_str(),
                                }
                            }
                        }
                    }
                }
                @if let Some(assets) = &self.assets {
                    (assets.present_table())
                }
                @if let Some(rows) = &self.unreleased.unreleased {
                    @if (!rows.is_empty()) {
                        table {
                            head { id("name"), "version", "commit" }
                            @for row in rows {
                                row {
                                    row.name.as_str(),
                                    row.version.as_str(),
                                    row.commit.as_str(),
                                }
                            }
                        }
                    }
                }
                fields {
                    "pending" => self.pending.to_string(),
                    @if (self.pending > 0) {
                        "max" => self.max.as_str(),
                    }
                    @match &self.assets {
                        Some(StatusAssets::Packages(plan)) => {
                            "tag" => plan.tag.as_str(),
                        }
                        Some(StatusAssets::Vendored(plan)) => {
                            "vendored" => plan.name.as_str(),
                            "version" => plan.version.as_str(),
                            "tag" => plan.tag.as_str(),
                        }
                        None => {
                            "assets" => "none",
                        }
                    }
                    @match (&self.unreleased.unreleased, &self.unreleased.unreleased_unchecked) {
                        (Some(rows), _) => {
                            "unreleased" => rows.len().to_string(),
                        }
                        (None, reason) => {
                            "unreleased" => format!(
                                "not checked ({})",
                                reason
                                    .as_ref()
                                    .map_or("unknown", |reason| reason.summary.as_str())
                            ),
                        }
                    }
                    @for partial in self.unreleased.partial.iter().flatten() {
                        "partial" => partial.partial_summary(),
                        @if let Some(stopped) = partial.stopped_summary() {
                            "stopped" => stopped,
                        }
                    }
                    "enforcement" => self.enforcement.label(),
                    @if let Some(gap) = self.enforcement.gap() {
                        "gate" => gap,
                    }
                }
            },
            &self.notices,
        )
    }
}

/// A package whose release HEAD still has to make.
#[derive(Serialize)]
pub(crate) struct ReleaseRow {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) commit: String,
}
