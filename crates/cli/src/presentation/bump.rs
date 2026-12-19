use ctl_core::prelude::{Document, Fields, Present, Table};
use serde::Serialize;
use verctl::ci;

use super::with_warnings;

#[derive(Serialize)]
pub(crate) struct InstructionsReport {
    instructions: String,
}

impl InstructionsReport {
    pub(crate) fn new(instructions: String) -> Self {
        Self { instructions }
    }
}

impl Present for InstructionsReport {
    fn present(&self) -> Document {
        Document::new().verbatim(self.instructions.clone())
    }
}

#[derive(Serialize)]
pub(crate) struct SkillReport {
    skill: String,
}

impl SkillReport {
    pub(crate) fn new(skill: String) -> Self {
        Self { skill }
    }
}

impl Present for SkillReport {
    fn present(&self) -> Document {
        Document::new().verbatim(self.skill.clone())
    }
}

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

impl Present for BumpReport {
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
            return with_warnings(Document::new().fields(fields), &self.notices);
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
    pub(crate) plan: ci::CiPlan,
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
