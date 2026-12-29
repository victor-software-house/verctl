//! Presentation of `check registry` and `check trust` reports.

use ctl_core::{Document, doc};
use verctl::{
    registry_check::{self, State as RegistryState, TrustpubOnly},
    trust_check::{Report as TrustReport, State as TrustState},
};

use super::with_findings;

/// The one-line result of a check over `total` crates, `failed` of them
/// failing.
fn crate_summary(total: usize, failed: usize) -> String {
    match (total, failed) {
        (0, _) => "ok, no crates.io crate".to_owned(),
        (_, 0) => format!("ok, {total} crate(s)"),
        _ => format!("failed, {failed} of {total} crate(s)"),
    }
}

/// The one-line result of `registry`: its crates, and the pending releases
/// the gate blocks.
pub(super) fn registry_summary(report: &registry_check::Report) -> String {
    let failed = report
        .crates
        .iter()
        .filter(|row| row.failure().is_some())
        .count();
    let crates = crate_summary(report.crates.len(), failed);
    let blocked = report.gate.as_ref().map_or(0, |gate| gate.failures().len());
    match (blocked, report.crate_failures().is_empty()) {
        (0, _) => crates,
        (_, true) => format!("failed, blocked by {blocked} incomplete release(s)"),
        (_, false) => format!("{crates}, blocked by {blocked} incomplete release(s)"),
    }
}

/// The one-line result of `trust`, which fails without a token.
pub(super) fn trust_summary(report: &TrustReport) -> String {
    match report {
        TrustReport::Unset { variable } => {
            format!("not checked, {variable} is unset")
        }
        TrustReport::Set {
            crates,
            repository: _,
            workflow: _,
        } => crate_summary(crates.len(), report.failures().len()),
    }
}

fn registry_row_cells(row: &registry_check::Row) -> (&'static str, String, String) {
    match &row.state {
        RegistryState::Missing => ("missing", "-".to_owned(), "-".to_owned()),
        RegistryState::New => ("new", "-".to_owned(), "-".to_owned()),
        RegistryState::Creates => ("created by this run", "-".to_owned(), "-".to_owned()),
        RegistryState::NotAtZero { version: _ } => ("not at 0.0.0", "-".to_owned(), "-".to_owned()),
        RegistryState::Present {
            owners,
            lacking,
            trusted,
            trustpub_only,
            expected: _,
        } => (
            match (lacking.is_empty(), trustpub_only) {
                (false, TrustpubOnly::Unprotected) => "lacks owner, allows tokens",
                (false, TrustpubOnly::Enforced | TrustpubOnly::Allowed) => "lacks owner",
                (true, TrustpubOnly::Unprotected) => "allows tokens",
                (true, TrustpubOnly::Enforced | TrustpubOnly::Allowed) => "ok",
            },
            if owners.is_empty() { "-".to_owned() } else { owners.join(", ") },
            trusted.label(),
        ),
    }
}

/// The `registry` table, its notices, and its failures.
pub(super) fn registry_details(report: &registry_check::Report) -> Document {
    let rows: Vec<(&str, &'static str, String, String)> = report
        .crates
        .iter()
        .map(|row| {
            let (state, owners, trusted) = registry_row_cells(row);
            (row.name.as_str(), state, owners, trusted)
        })
        .collect();
    with_findings(
        doc! {
            @if (!rows.is_empty()) {
                table {
                    head { id("crate"), "state", "owners", "trusted" }
                    @for (name, state, owners, trusted) in rows {
                        row { name, state, owners, trusted }
                    }
                }
            }
        },
        &report.notices(),
        &report.failures(),
    )
}

fn trust_row_cells(state: &TrustState) -> (&'static str, String) {
    match state {
        TrustState::Trusted => ("trusted", "-".to_owned()),
        TrustState::AllowsTokens => ("allows tokens", "-".to_owned()),
        TrustState::Untrusted { entries } => (
            "no entry",
            if entries.is_empty() {
                "-".to_owned()
            } else {
                entries
                    .iter()
                    .map(|entry| {
                        format!(
                            "{owner}/{name} {file}",
                            owner = entry.repository_owner,
                            name = entry.repository_name,
                            file = entry.workflow_filename
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        TrustState::Missing => ("missing", "-".to_owned()),
        TrustState::New => ("new", "-".to_owned()),
        TrustState::Creates => ("created by this run", "-".to_owned()),
        TrustState::Refused { detail } => ("refused", detail.clone()),
    }
}

/// The `trust` table, its notices, and its failures.
pub(super) fn trust_details(report: &TrustReport) -> Document {
    let rows: Vec<(&str, &'static str, String)> = match report {
        TrustReport::Set {
            crates,
            repository: _,
            workflow: _,
        } => crates
            .iter()
            .map(|row| {
                let (state, entries) = trust_row_cells(&row.state);
                (row.name.as_str(), state, entries)
            })
            .collect(),
        TrustReport::Unset { variable: _ } => Vec::new(),
    };
    with_findings(
        doc! {
            @if (!rows.is_empty()) {
                table {
                    head { id("crate"), "state", "entries" }
                    @for (name, state, entries) in rows {
                        row { name, state, entries }
                    }
                }
            }
        },
        &report.notices(),
        &report.failures(),
    )
}
