use ctl_core::format;
use ctl_core::prelude::{ColorMode, Destination, Outcome, Present, View};
use indoc::formatdoc;
use rstest::rstest;
use verctl::{gate, publish, registry_check, stop, versions};

use super::{
    AutoMergeOutcome, BumpReport, CheckReport, CheckResult, InitFileRow, InitNextStepRow,
    InitPackageRow, InitReport, PartialRow, ReleaseReport, ReleaseRow, Report, StatusFragment,
    StatusPackage, StatusReport, Unchecked, VersionCheckReport,
};

fn release_report(outcome: publish::Outcome) -> Report {
    Report::Release(ReleaseReport {
        outcome,
        packages: Vec::new(),
        releases: Vec::new(),
        allowed: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
        proof: Vec::new(),
        trust: Vec::new(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    })
}

/// A run that went past a proof shows it on its own row, and the JSON
/// lists it under `allowed`.
#[test]
fn an_allowed_proof_is_on_the_record_in_both_shapes() {
    let report = Report::Release(ReleaseReport {
        outcome: publish::Outcome::NothingToRelease,
        packages: Vec::new(),
        releases: Vec::new(),
        allowed: vec![publish::Exemption {
            check: publish::Check::WorkflowChange,
            reason: ".github/workflows/ at HEAD aaa differs from the default branch at bbb".into(),
        }],
        dry_run: false,
        notices: Vec::new(),
        proof: Vec::new(),
        trust: Vec::new(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            outcome  nothing to release
            allowed  workflow-change: .github/workflows/ at HEAD aaa differs from the default branch at bbb
        "},
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("json");
    let value: serde_json::Value = serde_json::from_str(json.text()).expect("JSON");
    assert_eq!(value["allowed"][0]["check"], "workflow-change");
    assert_eq!(
        value["allowed"][0]["reason"],
        ".github/workflows/ at HEAD aaa differs from the default branch at bbb"
    );
}

#[test]
fn nothing_to_release_says_so_in_both_shapes() {
    let report = release_report(publish::Outcome::NothingToRelease);
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            outcome  nothing to release
        "},
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("json");
    let value: serde_json::Value = serde_json::from_str(json.text()).expect("JSON");
    assert_eq!(value["outcome"], "nothing-to-release");
}

/// The report lists each check that ran, in both shapes.
#[test]
fn check_report_lists_each_check_that_ran() {
    let report = Report::Check(CheckReport {
        checks: vec![
            CheckResult::Fragments { ok: 2 },
            CheckResult::Served,
            CheckResult::Versions(VersionCheckReport {
                skip: None,
                rows: Vec::new(),
                notices: Vec::new(),
            }),
        ],
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty report");
    assert_eq!(pretty.stream(), Destination::Stdout);
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            fragments  ok, 2 fragment(s)
               served  ok
             versions  match
        "},
    );

    let json = View::new(&format::JSON, ColorMode::Always)
        .capture(&report)
        .expect("JSON report");
    assert_eq!(json.stream(), Destination::Stdout);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(json.text()).expect("JSON"),
        serde_json::json!({
            "checks": [
                { "check": "fragments", "ok": 2 },
                { "check": "served" },
                { "check": "versions", "skip": null, "rows": [] },
            ]
        })
    );
    assert!(!json.text().contains('\u{1b}'));
}

/// A drifted version fails the run, keeps its table and its error, and
/// still lists the checks that passed.
#[test]
fn a_drifted_version_fails_the_check_report() {
    let report = Report::Check(CheckReport {
        checks: vec![
            CheckResult::Served,
            CheckResult::Versions(VersionCheckReport {
                skip: None,
                rows: vec![versions::Row {
                    name: "demo".into(),
                    path: "Cargo.toml".into(),
                    local: "1.0.1".into(),
                    remote: Some("1.0.0".into()),
                    released: Some("1.0.0".into()),
                }],
                notices: Vec::new(),
            }),
        ],
    });
    assert_eq!(report.outcome(), Outcome::Error);
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(160)
        .capture(&report)
        .expect("pretty report");
    assert_eq!(pretty.stream(), Destination::Stderr);
    assert_eq!(
        pretty.text(),
        formatdoc! {"
              served  ok
            versions  differ

            ┌──────┬─────────┬───────┐
            │ name ┆ default ┆ local │
            ╞══════╪═════════╪═══════╡
            │ demo ┆ 1.0.0   ┆ 1.0.1 │
            └──────┴─────────┴───────┘

            error · manifest versions differ from the merge-base of the default branch (demo 1.0.0 -> 1.0.1); write a .changeset fragment instead of editing versions
        "}
    );
}

fn sample_registry_report() -> Report {
    Report::Check(CheckReport {
        checks: vec![CheckResult::Registry(registry_check::Report {
            crates: vec![
                registry_check::Row {
                    name: "demo".into(),
                    origin: registry_check::Origin::DefaultBranch,
                    state: registry_check::State::Present {
                        owners: vec!["alice".into()],
                        expected: Some(vec!["any-victor".into()]),
                        lacking: vec!["any-victor".into()],
                        trusted: registry_check::Evidence::Untrusted,
                        trustpub_only: registry_check::TrustpubOnly::Enforced,
                    },
                },
                registry_check::Row {
                    name: "demo-core".into(),
                    origin: registry_check::Origin::DefaultBranch,
                    state: registry_check::State::Present {
                        owners: vec!["any-victor".into()],
                        expected: Some(vec!["any-victor".into()]),
                        lacking: Vec::new(),
                        trusted: registry_check::Evidence::ThisRepository {
                            repository: "acme/demo".into(),
                        },
                        trustpub_only: registry_check::TrustpubOnly::Enforced,
                    },
                },
            ],
            gate: None,
        })],
    })
}

/// A registry report with one crate that lacks an owner and one that is
/// ready: the table shows both, the failure is an error, and the run
/// fails, in both shapes.
#[test]
fn a_registry_report_shows_every_crate_and_fails_on_one() {
    let report = sample_registry_report();
    assert_eq!(report.outcome(), Outcome::Error);
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(&report)
        .expect("pretty report");
    assert_eq!(pretty.stream(), Destination::Stderr);
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            registry  failed, 1 of 2 crate(s)

            ┌───────────┬─────────────┬────────────┬────────────────────────┐
            │ crate     ┆ state       ┆ owners     ┆ trusted                │
            ╞═══════════╪═════════════╪════════════╪════════════════════════╡
            │ demo      ┆ lacks owner ┆ alice      ┆ not trusted            │
            │ demo-core ┆ ok          ┆ any-victor ┆ trusted from acme/demo │
            └───────────┴─────────────┴────────────┴────────────────────────┘

            error · demo: lacks owner any-victor on crates.io, which lists alice; add it with `cargo owner --add`, or change owners
            in .config/ver.toml
        "}
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .capture(&report)
        .expect("JSON report");
    assert_eq!(
        json.text(),
        verctl_test_support::fixture!("presentation/registry-check-report.json").text()
    );
}

#[test]
fn empty_version_dry_run_reports_both_states() {
    let report = Report::Bump(BumpReport {
        bumps: Vec::new(),
        changelog: String::new(),
        consume: Vec::new(),
        pins: Vec::new(),
        pr: None,
        auto_merge: None,
        closed_pr: None,
        after: Vec::new(),
        dry_run: true,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("version report");
    insta::assert_snapshot!(pretty.text(), @"
      no-op  no version-changing fragments
    dry-run  nothing written
    ");
}

#[test]
fn closed_stale_version_pr_renders_closed_row() {
    let url = "https://github.com/acme/demo/pull/42";
    let report = Report::Bump(BumpReport {
        bumps: Vec::new(),
        changelog: String::new(),
        consume: Vec::new(),
        pins: Vec::new(),
        pr: None,
        auto_merge: None,
        closed_pr: Some(url.to_owned()),
        after: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("version report");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            closed  {url}
        "}
    );
}

#[rstest]
#[case::enabled(AutoMergeOutcome::Enabled, "enabled")]
#[case::disabled(AutoMergeOutcome::Disabled, "disabled")]
fn version_pr_auto_merge_renders_row(#[case] outcome: AutoMergeOutcome, #[case] label: &str) {
    let url = "https://github.com/acme/demo/pull/42";
    let report = Report::Bump(BumpReport {
        bumps: Vec::new(),
        changelog: String::new(),
        consume: Vec::new(),
        pins: Vec::new(),
        pr: Some(url.to_owned()),
        auto_merge: Some(outcome),
        closed_pr: None,
        after: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("version report");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
                    pr  {url}
            auto-merge  {label}
        "}
    );
}

/// A release URL is copied out of CI logs, so the fallback width must not
/// break it across lines.
#[test]
fn release_urls_stay_whole_at_the_fallback_width() {
    let url = "https://github.com/victor-software-house/example-repository/releases/tag/example-package@12.34.56";
    let report = Report::Release(ReleaseReport {
        outcome: publish::Outcome::Released,
        packages: Vec::new(),
        releases: vec![url.into()],
        allowed: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
        proof: Vec::new(),
        trust: Vec::new(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("publish report");
    insta::assert_snapshot!(pretty.text(), @"release  https://github.com/victor-software-house/example-repository/releases/tag/example-package@12.34.56");
}

#[test]
fn releases_without_packages_have_no_empty_table() {
    let report = Report::Release(ReleaseReport {
        outcome: publish::Outcome::Released,
        packages: Vec::new(),
        releases: vec!["https://example.test/v1".into()],
        allowed: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
        proof: Vec::new(),
        trust: Vec::new(),
        awaiting_bootstrap: Vec::new(),
        steps: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("publish report");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            release  https://example.test/v1
        "},
    );
}

#[test]
fn awaiting_bootstrap_renders_draft_crates_and_succeeds() {
    let report = Report::Release(ReleaseReport {
        outcome: publish::Outcome::AwaitingBootstrap,
        packages: Vec::new(),
        releases: vec!["https://example.test/draft/1".into()],
        allowed: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
        proof: Vec::new(),
        trust: Vec::new(),
        awaiting_bootstrap: vec!["demo-core".into(), "demo-cli".into()],
        steps: Vec::new(),
    });
    assert_eq!(report.outcome(), Outcome::Success);
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
              outcome  awaiting bootstrap
                draft  https://example.test/draft/1
            bootstrap  demo-core
            bootstrap  demo-cli
                 next  verctl release bootstrap
        "},
    );
}

#[test]
fn awaiting_bootstrap_with_published_prerequisites_renders_table_and_fields() {
    let report = Report::Release(ReleaseReport {
        outcome: publish::Outcome::AwaitingBootstrap,
        packages: vec![publish::Row {
            name: "demo-core".into(),
            version: "0.7.0".into(),
            via: "cargo".into(),
            note: None,
        }],
        releases: vec!["https://example.test/draft/1".into()],
        allowed: Vec::new(),
        dry_run: false,
        notices: Vec::new(),
        proof: Vec::new(),
        trust: Vec::new(),
        awaiting_bootstrap: vec!["demo-cli".into()],
        steps: Vec::new(),
    });
    assert_eq!(report.outcome(), Outcome::Success);
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            ┌───────────┬─────────┬───────┐
            │ name      ┆ version ┆ via   │
            ╞═══════════╪═════════╪═══════╡
            │ demo-core ┆ 0.7.0   ┆ cargo │
            └───────────┴─────────┴───────┘

              outcome  awaiting bootstrap
                draft  https://example.test/draft/1
            bootstrap  demo-cli
                 next  verctl release bootstrap
        "},
    );
}

#[test]
fn status_report_uses_one_model_for_table_and_json() {
    let report = Report::Status(StatusReport {
        pending: 1,
        max: "minor".into(),
        fragments: vec![StatusFragment {
            file: "change.md".into(),
            max: "minor".into(),
            packages: vec![StatusPackage {
                name: "demo".into(),
                bump: "minor".into(),
            }],
        }],
        assets: None,
        unreleased: Some(vec![ReleaseRow {
            name: "demo".into(),
            version: "0.3.1".into(),
            commit: "aaa".into(),
        }]),
        unreleased_unchecked: None,
        partial: None,
        enforcement: gate::Enforcement::MergeQueue,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty report");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            ┌───────────┬─────────┬───────┐
            │ file      ┆ package ┆ bump  │
            ╞═══════════╪═════════╪═══════╡
            │ change.md ┆ demo    ┆ minor │
            └───────────┴─────────┴───────┘

            ┌──────┬─────────┬────────┐
            │ name ┆ version ┆ commit │
            ╞══════╪═════════╪════════╡
            │ demo ┆ 0.3.1   ┆ aaa    │
            └──────┴─────────┴────────┘

                pending  1
                    max  minor
                 assets  none
             unreleased  1
            enforcement  merge queue
        "},
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .capture(&report)
        .expect("JSON report");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(json.text()).expect("JSON"),
        serde_json::json!({
            "pending": 1,
            "max": "minor",
            "fragments": [{
                "file": "change.md",
                "max": "minor",
                "packages": [{ "name": "demo", "bump": "minor" }],
            }],
            "assets": null,
            "unreleased": [{ "name": "demo", "version": "0.3.1", "commit": "aaa" }],
            "unreleased_unchecked": null,
            "partial": null,
            "enforcement": { "state": "merge-queue" },
        })
    );
}

/// A release that crates.io stopped partway shows its count and the cause
/// its draft records, in both shapes (task 1.2 of release-order).
#[test]
fn a_partial_release_shows_its_count_and_its_cause() {
    let row = |name: &str| ReleaseRow {
        name: name.into(),
        version: "0.4.0".into(),
        commit: "aaa".into(),
    };
    let report = Report::Status(StatusReport {
        pending: 0,
        max: "none".into(),
        fragments: Vec::new(),
        assets: None,
        unreleased: Some(vec![row("core"), row("util"), row("app")]),
        unreleased_unchecked: None,
        partial: Some(vec![PartialRow {
            tag: "v0.4.0".into(),
            live: Some(1),
            total: 3,
            noun: "crates".into(),
            stop: stop::Record::Read(stop::Stop::new(
                "util",
                "0.4.0",
                "429 Too Many Requests",
                Some("Fri, 13 Nov 2026 19:00:00 GMT".into()),
            )),
        }]),
        enforcement: gate::Enforcement::MergeQueue,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
            ┌──────┬─────────┬────────┐
            │ name ┆ version ┆ commit │
            ╞══════╪═════════╪════════╡
            │ core ┆ 0.4.0   ┆ aaa    │
            │ util ┆ 0.4.0   ┆ aaa    │
            │ app  ┆ 0.4.0   ┆ aaa    │
            └──────┴─────────┴────────┘

                pending  0
                 assets  none
             unreleased  3
                partial  v0.4.0: partially published: 1 of 3 crates live
                stopped  util 0.4.0: 429 Too Many Requests, resume after Fri, 13 Nov 2026 19:00:00 GMT (as the last run reported)
            enforcement  merge queue
        "},
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .capture(&report)
        .expect("json");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(json.text()).expect("JSON")["partial"],
        serde_json::json!([{
            "tag": "v0.4.0",
            "live": 1,
            "total": 3,
            "noun": "crates",
            "stop": {
                "state": "read",
                "package": "util",
                "version": "0.4.0",
                "cause": "429 Too Many Requests",
                "retry_after": "Fri, 13 Nov 2026 19:00:00 GMT"
            }
        }])
    );
}

/// A stop record that does not parse is named as unreadable, never
/// trusted in part.
#[test]
fn an_unreadable_stop_record_is_named() {
    let report = Report::Status(StatusReport {
        pending: 0,
        max: "none".into(),
        fragments: Vec::new(),
        assets: None,
        unreleased: Some(Vec::new()),
        unreleased_unchecked: None,
        partial: Some(vec![PartialRow {
            tag: "v0.4.0".into(),
            live: Some(2),
            total: 3,
            noun: "packages".into(),
            stop: stop::Record::Unreadable,
        }]),
        enforcement: gate::Enforcement::MergeQueue,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
                pending  0
                 assets  none
             unreleased  0
                partial  v0.4.0: partially published: 2 of 3 packages live
                stopped  stop record unreadable
            enforcement  merge queue
        "},
    );
}

/// An unchecked list is `null` with a reason, never `[]`, so automation
/// cannot read "not checked" as "nothing pending".
#[test]
fn unchecked_unreleased_is_null_with_its_reason() {
    let report = Report::Status(StatusReport {
        pending: 0,
        max: "none".into(),
        fragments: Vec::new(),
        assets: None,
        unreleased: None,
        unreleased_unchecked: Some(Unchecked::missing_token()),
        partial: None,
        enforcement: gate::Enforcement::MergeQueue,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
                pending  0
                 assets  none
             unreleased  not checked (no GITHUB_TOKEN or GH_TOKEN)
            enforcement  merge queue
        "},
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .capture(&report)
        .expect("json");
    let value: serde_json::Value = serde_json::from_str(json.text()).expect("JSON");
    assert!(value["unreleased"].is_null());
    assert_eq!(value["unreleased_unchecked"], "no GITHUB_TOKEN or GH_TOKEN");
}

/// A failed check shows its top-level message to a person and keeps the
/// whole chain in JSON.
#[test]
fn a_failed_check_shows_its_message_and_keeps_its_chain() {
    let error = anyhow::anyhow!("the clone is shallow").context("cannot find the version commit");
    let report = Report::Status(StatusReport {
        pending: 0,
        max: "none".into(),
        fragments: Vec::new(),
        assets: None,
        unreleased: None,
        unreleased_unchecked: Some(Unchecked::failed(&error)),
        partial: None,
        enforcement: gate::Enforcement::MergeQueue,
        notices: Vec::new(),
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty");
    assert_eq!(
        pretty.text(),
        formatdoc! {"
                pending  0
                 assets  none
             unreleased  not checked (cannot find the version commit)
            enforcement  merge queue
        "},
    );
    let json = View::new(&format::JSON, ColorMode::Never)
        .capture(&report)
        .expect("json");
    let value: serde_json::Value = serde_json::from_str(json.text()).expect("JSON");
    assert_eq!(
        value["unreleased_unchecked"],
        "cannot find the version commit: the clone is shallow"
    );
}

/// `InitReport` renders packages, reconciled files, and next steps in pretty
/// output, while keeping JSON free of ANSI escapes under `ColorMode::Always`.
#[test]
fn init_report_renders_tables_and_plain_json() {
    let report = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: Some("example-org/sample".to_owned()),
        packages: vec![InitPackageRow {
            name: "sample".to_owned(),
            version: "0.1.0".to_owned(),
            via: "cargo".to_owned(),
        }],
        files: vec![InitFileRow {
            path: ".config/ver.toml".to_owned(),
            action: "create".to_owned(),
            detail: "verctl config".to_owned(),
        }],
        written: vec![".config/ver.toml".to_owned()],
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: false,
        cancelled: false,
        notices: Vec::new(),
        next_steps: vec![InitNextStepRow {
            label: "verify".to_owned(),
            command: "ver check".to_owned(),
        }],
        rendered_interactively: false,
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty");
    assert!(!pretty.text().trim().is_empty());

    let json = View::new(&format::JSON, ColorMode::Always)
        .capture(&report)
        .expect("json");
    assert!(!json.text().contains('\x1b'));
    let value: serde_json::Value = serde_json::from_str(json.text()).expect("JSON");
    assert_eq!(value["packages"][0]["name"], "sample");
    assert_eq!(value["written"][0], ".config/ver.toml");
    assert_eq!(value["next_steps"][0]["command"], "ver check");

    let cancelled = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: None,
        packages: Vec::new(),
        files: Vec::new(),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: true,
        cancelled: true,
        notices: Vec::new(),
        next_steps: vec![InitNextStepRow {
            label: "skipped".to_owned(),
            command: "ver check".to_owned(),
        }],
        rendered_interactively: false,
    });
    let cancelled_pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&cancelled)
        .expect("cancelled pretty");
    assert_eq!(
        cancelled_pretty.text(),
        formatdoc! {"
            root    /repo
            status  canceled
        "},
    );

    let dry_run = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: None,
        packages: Vec::new(),
        files: Vec::new(),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: true,
        cancelled: false,
        notices: Vec::new(),
        next_steps: Vec::new(),
        rendered_interactively: false,
    });
    let dry_pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&dry_run)
        .expect("dry run pretty");
    assert_eq!(
        dry_pretty.text(),
        formatdoc! {"
            root     /repo
            dry-run  nothing written
        "},
    );

    let interactive = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: None,
        packages: Vec::new(),
        files: Vec::new(),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: false,
        cancelled: false,
        notices: Vec::new(),
        next_steps: Vec::new(),
        rendered_interactively: true,
    });
    let interactive_pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&interactive)
        .expect("interactive pretty");
    assert!(interactive_pretty.text().trim().is_empty());
}
