use ctl_core::{Document, Present, doc, text::StrExt};
use serde::Serialize;
use verctl::ci::CiPlan;

use super::with_warnings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum AutoMergeOutcome {
    Enabled,
    Disabled,
}

#[derive(Clone, Serialize)]
pub(crate) struct BumpReport {
    pub(crate) bumps: Vec<VersionBump>,
    pub(crate) changelog: String,
    pub(crate) consume: Vec<String>,
    pub(crate) pins: Vec<String>,
    pub(crate) pr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) auto_merge: Option<AutoMergeOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) closed_pr: Option<String>,
    pub(crate) after: Vec<String>,
    pub(crate) dry_run: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

#[derive(Clone, Serialize)]
pub(crate) struct VersionBump {
    pub(crate) name: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) bump: String,
}

impl VersionBump {
    pub(crate) fn new(
        name: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
        bump: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            from: from.into(),
            to: to.into(),
            bump: bump.into(),
        }
    }
}

impl Present for BumpReport {
    fn present(&self) -> Document {
        let no_version_change = self.bumps.is_empty()
            && self.changelog.is_blank()
            && self.consume.is_empty()
            && self.pins.is_empty()
            && self.after.is_empty()
            && self.closed_pr.is_none()
            && self.pr.as_deref().is_none_or(|pr| pr == "no-op");
        if no_version_change {
            return with_warnings(
                doc! {
                    fields {
                        "no-op" => "no version-changing fragments",
                        @if (self.dry_run) {
                            "dry-run" => "nothing written",
                        }
                    }
                },
                &self.notices,
            );
        }
        let has_fields = !self.consume.is_empty()
            || !self.pins.is_empty()
            || self.pr.is_some()
            || self.auto_merge.is_some()
            || self.closed_pr.is_some()
            || !self.after.is_empty()
            || self.dry_run;
        with_warnings(
            doc! {
                @if (!self.bumps.is_empty()) {
                    table {
                        head { id("name"), "from", "to", "bump" }
                        @for bump in &self.bumps {
                            row {
                                bump.name.as_str(),
                                bump.from.as_str(),
                                bump.to.as_str(),
                                bump.bump.as_str(),
                            }
                        }
                    }
                }
                @if (!self.changelog.is_blank()) {
                    p { (self.changelog.trim_end()) }
                }
                @if (has_fields) {
                    fields {
                        @for file in &self.consume {
                            "consume" => file.as_str(),
                        }
                        @for file in &self.pins {
                            "pin" => file.as_str(),
                        }
                        @if let Some(pr) = &self.pr {
                            "pr" => pr.as_str(),
                        }
                        @if let Some(outcome) = self.auto_merge {
                            "auto-merge" => match outcome {
                                AutoMergeOutcome::Enabled => "enabled",
                                AutoMergeOutcome::Disabled => "disabled",
                            },
                        }
                        @if let Some(closed) = &self.closed_pr {
                            "closed" => closed.as_str(),
                        }
                        @for command in &self.after {
                            "after" => command.as_str(),
                        }
                        @if (self.dry_run) {
                            "dry-run" => "nothing written",
                        }
                    }
                }
            },
            &self.notices,
        )
    }
}

#[derive(Serialize)]
pub(crate) struct RenderReport {
    pub(crate) files: Vec<String>,
}

impl Present for RenderReport {
    fn present(&self) -> Document {
        doc! {
            fields {
                @if (self.files.is_empty()) {
                    "files" => "none",
                } else {
                    @for file in &self.files {
                        "file" => file.as_str(),
                    }
                }
            }
        }
    }
}

#[derive(Serialize)]
pub(crate) struct CiReport {
    #[serde(flatten)]
    pub(crate) plan: CiPlan,
}

impl Present for CiReport {
    fn present(&self) -> Document {
        doc! {
            table {
                head { code("check"), "runs-on" }
                @for job in &self.plan.matrix.include {
                    row { job.name.as_str(), job.labels.join(", ") }
                }
            }
        }
    }
}
