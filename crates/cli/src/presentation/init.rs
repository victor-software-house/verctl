use ctl_core::prelude::{Column, Document, Fields, Present, Table};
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
        let mut document = Document::new();
        let mut header = Fields::new().row("root", self.root.clone());
        if let Some(remote) = &self.remote {
            header = header.row("remote", remote.clone());
        }
        if self.cancelled {
            header = header.row("status", "canceled");
        } else if self.dry_run {
            header = header.row("dry-run", "nothing written");
        }
        document = document.fields(header);

        if !self.packages.is_empty() {
            let packages = self.packages.iter().fold(
                Table::new([
                    Column::id("name"),
                    Column::text("version"),
                    Column::text("via"),
                ]),
                |table, pkg| table.row([pkg.name.clone(), pkg.version.clone(), pkg.via.clone()]),
            );
            document = document.table(packages);
        }

        if !self.files.is_empty() {
            let files = self.files.iter().fold(
                Table::new([
                    Column::code("action"),
                    Column::text("path"),
                    Column::text("detail"),
                ]),
                |table, file| {
                    table.row([file.action.clone(), file.path.clone(), file.detail.clone()])
                },
            );
            document = document.table(files);
        }

        if !self.next_steps.is_empty() && !self.cancelled {
            let steps = self.next_steps.iter().fold(Fields::new(), |fields, step| {
                fields.row(step.label.clone(), step.command.clone())
            });
            document = document.fields(steps);
        }

        with_warnings(document, &self.notices)
    }
}

#[cfg(test)]
mod tests;
