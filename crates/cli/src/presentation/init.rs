use ctl_core::{Document, Present, doc};
use serde::Serialize;

use super::with_warnings;

/// Serializable report returned by `ver init`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct InitReport {
    pub(crate) root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) remote: Option<String>,
    pub(crate) packages: Vec<InitPackageRow>,
    pub(crate) files: Vec<InitFileRow>,
    pub(crate) written: Vec<String>,
    pub(crate) skipped: Vec<String>,
    pub(crate) unchanged: Vec<String>,
    pub(crate) dry_run: bool,
    pub(crate) cancelled: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) next_steps: Vec<InitNextStepRow>,
    #[serde(skip)]
    pub(crate) rendered_interactively: bool,
}

/// One detected package shown in [`InitReport`].
#[derive(Clone, Debug, Serialize)]
pub(crate) struct InitPackageRow {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) via: String,
}

/// One planned or reconciled file entry shown in [`InitReport`].
#[derive(Clone, Debug, Serialize)]
pub(crate) struct InitFileRow {
    pub(crate) path: String,
    pub(crate) action: String,
    pub(crate) detail: String,
}

/// One tailored follow-up step shown in [`InitReport`].
#[derive(Clone, Debug, Serialize)]
pub(crate) struct InitNextStepRow {
    pub(crate) label: String,
    pub(crate) command: String,
}

impl Present for InitReport {
    fn present(&self) -> Document {
        if self.rendered_interactively {
            return Document::new();
        }
        with_warnings(
            doc! {
                fields {
                    "root" => self.root.as_str(),
                    @if let Some(remote) = &self.remote {
                        "remote" => remote.as_str(),
                    }
                    @match (self.cancelled, self.dry_run) {
                        (true, _) => { "status" => "canceled", }
                        (false, true) => { "dry-run" => "nothing written", }
                        (false, false) => {}
                    }
                }
                @if (!self.packages.is_empty()) {
                    table {
                        head { id("name"), "version", "via" }
                        @for pkg in &self.packages {
                            row { pkg.name.as_str(), pkg.version.as_str(), pkg.via.as_str() }
                        }
                    }
                }
                @if (!self.files.is_empty()) {
                    table {
                        head { code("action"), "path", "detail" }
                        @for file in &self.files {
                            row { file.action.as_str(), file.path.as_str(), file.detail.as_str() }
                        }
                    }
                }
                @if (!self.next_steps.is_empty() && !self.cancelled) {
                    fields {
                        @for step in &self.next_steps {
                            step.label.as_str() => step.command.as_str(),
                        }
                    }
                }
            },
            &self.notices,
        )
    }
}

#[cfg(test)]
mod tests;
