use ctl_core::prelude::{Document, Notice, NoticeLevel, Outcome, Present};
use ctl_core::shell::Script;
use serde::Serialize;

mod bump;
mod check;
mod init;
mod registry;
mod release;
mod status;
mod summary;

pub(crate) use bump::{
    AutoMergeOutcome, BumpReport, CiReport, InstructionsReport, RenderReport, SkillReport,
    VersionBump,
};
pub(crate) use check::{CheckReport, CheckResult, SemverReport, VersionCheckReport};
pub(crate) use init::{InitFileRow, InitNextStepRow, InitPackageRow, InitReport};
pub(crate) use release::{
    AssetsReport, CratesReport, PackslipReport, ReleaseReport, VendoredReport,
};
pub(crate) use status::{
    PartialRow, ReleaseRow, StatusAssets, StatusFragment, StatusPackage, StatusReport, Unchecked,
};
pub(crate) use summary::write_release_summary;

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Report {
    Instructions(InstructionsReport),
    Skill(SkillReport),
    Init(InitReport),
    Check(CheckReport),
    Status(StatusReport),
    Bump(BumpReport),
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

impl Report {
    pub(crate) fn push_notice(&mut self, notice: String) {
        match self {
            Self::Bump(report) => report.notices.push(notice),
            Self::Release(report) => report.notices.push(notice),
            Self::Assets(report) => report.notices.push(notice),
            Self::Vendored(report) => report.notices.push(notice),
            Self::Packslip(report) => report.notices.push(notice),
            Self::Semver(report) => report.notices.push(notice),
            Self::Instructions(_)
            | Self::Skill(_)
            | Self::Init(_)
            | Self::Check(_)
            | Self::Status(_)
            | Self::Crates(_)
            | Self::Render(_)
            | Self::Ci(_)
            | Self::Script(_) => {}
        }
    }
}

impl Present for Report {
    fn present(&self) -> Document {
        match self {
            Self::Instructions(report) => report.present(),
            Self::Skill(report) => report.present(),
            Self::Init(report) => report.present(),
            Self::Check(report) => report.present(),
            Self::Status(report) => report.present(),
            Self::Bump(report) => report.present(),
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
            | Self::Skill(_)
            | Self::Init(_)
            | Self::Status(_)
            | Self::Bump(_)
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

/// `document` with one warning per notice and one error per failure.
fn with_findings(document: Document, notices: &[String], failures: &[String]) -> Document {
    failures
        .iter()
        .fold(with_warnings(document, notices), |document, failure| {
            document.notice(Notice::new(NoticeLevel::Error, failure.clone()))
        })
}

/// `document` with one warning per notice.
fn with_warnings(document: Document, notices: &[String]) -> Document {
    notices.iter().fold(document, |document, notice| {
        document.notice(Notice::new(NoticeLevel::Warning, notice.clone()))
    })
}

#[cfg(test)]
mod tests;
