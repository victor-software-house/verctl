//! Presentation of `check registry` and `check trust` reports.

use ctl_core::prelude::{Column, Document, Table};
use verctl::registry_check::{self, TrustpubOnly};
use verctl::trust_check;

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
pub(super) fn trust_summary(report: &trust_check::Report) -> String {
    match report {
        trust_check::Report::Unset { variable } => {
            format!("not checked, {variable} is unset")
        }
        trust_check::Report::Set {
            crates,
            repository: _,
            workflow: _,
        } => crate_summary(crates.len(), report.failures().len()),
    }
}

/// `document` with the `registry` table, its notices, and its failures.
pub(super) fn registry_details(report: &registry_check::Report, document: Document) -> Document {
    if report.crates.is_empty() {
        return with_findings(document, &report.notices(), &report.failures());
    }
    let table = report.crates.iter().fold(
        Table::new([
            Column::id("crate"),
            Column::text("state"),
            Column::text("owners"),
            Column::text("trusted"),
        ]),
        |table, row| {
            let (state, owners, trusted) = match &row.state {
                registry_check::State::Missing => ("missing", "-".to_owned(), "-".to_owned()),
                registry_check::State::New => ("new", "-".to_owned(), "-".to_owned()),
                registry_check::State::Creates => {
                    ("created by this run", "-".to_owned(), "-".to_owned())
                }
                registry_check::State::NotAtZero { version: _ } => {
                    ("not at 0.0.0", "-".to_owned(), "-".to_owned())
                }
                registry_check::State::Present {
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
            };
            table.row([row.name.clone(), state.to_owned(), owners, trusted])
        },
    );
    with_findings(document.table(table), &report.notices(), &report.failures())
}

/// `document` with the `trust` table, its notices, and its failures.
pub(super) fn trust_details(report: &trust_check::Report, document: Document) -> Document {
    let document = match report {
        trust_check::Report::Set {
            crates,
            repository: _,
            workflow: _,
        } if !crates.is_empty() => document.table(crates.iter().fold(
            Table::new([
                Column::id("crate"),
                Column::text("state"),
                Column::text("entries"),
            ]),
            |table, row| {
                let (state, entries) = match &row.state {
                    trust_check::State::Trusted => ("trusted", "-".to_owned()),
                    trust_check::State::AllowsTokens => ("allows tokens", "-".to_owned()),
                    trust_check::State::Untrusted { entries } => (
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
                    trust_check::State::Missing => ("missing", "-".to_owned()),
                    trust_check::State::New => ("new", "-".to_owned()),
                    trust_check::State::Creates => ("created by this run", "-".to_owned()),
                    trust_check::State::Refused { detail } => ("refused", detail.clone()),
                };
                table.row([row.name.clone(), state.to_owned(), entries])
            },
        )),
        trust_check::Report::Set {
            repository: _,
            workflow: _,
            crates: _,
        }
        | trust_check::Report::Unset { variable: _ } => document,
    };
    with_findings(document, &report.notices(), &report.failures())
}
