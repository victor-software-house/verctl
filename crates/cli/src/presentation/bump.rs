use ctl_core::{
    prelude::{Column, Document, Fields, Present, Table},
    text::StrExt,
};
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
            let mut fields = Fields::new().row("no-op", "no version-changing fragments");
            if self.dry_run {
                fields = fields.row("dry-run", "nothing written");
            }
            return with_warnings(Document::new().fields(fields), &self.notices);
        }
        let mut document = Document::new();
        if !self.bumps.is_empty() {
            let table = self.bumps.iter().fold(
                Table::new([
                    Column::id("name"),
                    Column::text("from"),
                    Column::text("to"),
                    Column::text("bump"),
                ]),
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
        if !self.changelog.is_blank() {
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
        if let Some(outcome) = self.auto_merge {
            fields = fields.row(
                "auto-merge",
                match outcome {
                    AutoMergeOutcome::Enabled => "enabled",
                    AutoMergeOutcome::Disabled => "disabled",
                },
            );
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
        let document = if fields.is_empty() { document } else { document.fields(fields) };
        with_warnings(document, &self.notices)
    }
}

#[derive(Serialize)]
pub(crate) struct RenderReport {
    pub(crate) files: Vec<String>,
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
pub(crate) struct CiReport {
    #[serde(flatten)]
    pub(crate) plan: CiPlan,
}

impl Present for CiReport {
    fn present(&self) -> Document {
        let table = self.plan.matrix.include.iter().fold(
            Table::new([Column::code("check"), Column::text("runs-on")]),
            |table, job| table.row([job.name.clone(), job.labels.join(", ")]),
        );
        Document::new().table(table)
    }
}
