use ctl_core::{
    format,
    prelude::{ColorMode, Outcome, Present, View},
};
use indoc::indoc;
use insta::assert_snapshot;
use rstest::rstest;
use verctl::{
    ci::{CiJob, CiPlan, Matrix as CiMatrix},
    config::ReleaseCheck,
    first_publish,
    publish::{self, Outcome as PublishOutcome, Run},
    registry_check::{self, Evidence, Origin, ProofRow, State as RegistryState, TrustpubOnly},
    steps::{StepOutcome, StepRow},
    trust_check::{self, Report as TrustReport, State as TrustState},
};
use verctl_registry::GithubConfig;

use crate::presentation::{
    CheckReport, CheckResult, CiReport, CratesReport, ReleaseReport, RenderReport, Report,
    SemverReport,
};

fn render_pretty(report: &impl Present) -> String {
    View::new(&format::PRETTY, ColorMode::Never)
        .width(120)
        .capture(report)
        .expect("pretty render")
        .text()
        .to_owned()
}

fn registry_fixture() -> registry_check::Report {
    registry_check::Report {
        crates: vec![
            registry_check::Row {
                name: "new-crate".to_owned(),
                origin: Origin::PullRequest,
                state: RegistryState::New,
            },
            registry_check::Row {
                name: "created-crate".to_owned(),
                origin: Origin::DefaultBranch,
                state: RegistryState::Creates,
            },
            registry_check::Row {
                name: "nonzero-crate".to_owned(),
                origin: Origin::PullRequest,
                state: RegistryState::NotAtZero {
                    version: "0.1.0".to_owned(),
                },
            },
            registry_check::Row {
                name: "open-crate".to_owned(),
                origin: Origin::DefaultBranch,
                state: RegistryState::Present {
                    owners: vec!["alice".to_owned()],
                    expected: Some(vec!["alice".to_owned()]),
                    lacking: Vec::new(),
                    trusted: Evidence::ThisRepository {
                        repository: "org/repo".to_owned(),
                    },
                    trustpub_only: TrustpubOnly::Unprotected,
                },
            },
            registry_check::Row {
                name: "bad-crate".to_owned(),
                origin: Origin::DefaultBranch,
                state: RegistryState::Present {
                    owners: Vec::new(),
                    expected: Some(vec!["alice".to_owned()]),
                    lacking: vec!["alice".to_owned()],
                    trusted: Evidence::OtherRepository {
                        repository: "other/repo".to_owned(),
                    },
                    trustpub_only: TrustpubOnly::Unprotected,
                },
            },
        ],
        gate: None,
    }
}

fn trust_fixture() -> TrustReport {
    let other_entry: GithubConfig = serde_json::from_value(serde_json::json!({
        "repository_owner": "other",
        "repository_name": "repo",
        "workflow_filename": "ci.yml",
        "environment": null,
    }))
    .expect("github config");
    TrustReport::Set {
        repository: Some("org/repo".to_owned()),
        workflow: "release.yml".to_owned(),
        crates: vec![
            trust_check::Row {
                name: "c-trusted".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::Trusted,
            },
            trust_check::Row {
                name: "c-tokens".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::AllowsTokens,
            },
            trust_check::Row {
                name: "c-empty".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::Untrusted {
                    entries: Vec::new(),
                },
            },
            trust_check::Row {
                name: "c-other".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::Untrusted {
                    entries: vec![other_entry],
                },
            },
            trust_check::Row {
                name: "c-missing".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::Missing,
            },
            trust_check::Row {
                name: "c-new".to_owned(),
                origin: Origin::PullRequest,
                state: TrustState::New,
            },
            trust_check::Row {
                name: "c-creates".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::Creates,
            },
            trust_check::Row {
                name: "c-refused".to_owned(),
                origin: Origin::DefaultBranch,
                state: TrustState::Refused {
                    detail: "forbidden".to_owned(),
                },
            },
        ],
    }
}

#[test]
fn semver_report_renders_empty_state() {
    let empty = SemverReport {
        crates: Vec::new(),
        notices: vec!["skipped offline".to_owned()],
    };
    assert_eq!(
        render_pretty(&empty),
        indoc! {"
            no-op  no crates.io crate

            warning · skipped offline
        "}
    );
}

#[test]
fn check_report_renders_registry_and_trust_states() {
    let report = CheckReport {
        checks: vec![
            CheckResult::Registry(registry_fixture()),
            CheckResult::Trust(trust_fixture()),
            CheckResult::Trust(TrustReport::Unset {
                variable: "VERCTL_OWNER_TOKEN",
            }),
        ],
    };
    assert_eq!(report.outcome(), Outcome::Error);
    assert_snapshot!("check_report_registry_and_trust", render_pretty(&report));
}

#[test]
fn release_report_covers_noop_and_bootstrap() {
    let noop = Report::Release(ReleaseReport {
        run: Run::builder().outcome(PublishOutcome::Released).build(),
        dry_run: false,
        notices: Vec::new(),
        trust: Vec::new(),
    });
    assert_eq!(render_pretty(&noop), "no-op  nothing to publish\n");

    let bootstrap = ReleaseReport {
        run: Run::builder()
            .outcome(PublishOutcome::AwaitingBootstrap)
            .published(publish::Summary {
                packages: vec![publish::Row {
                    name: "demo".to_owned(),
                    version: "0.1.0".to_owned(),
                    via: "cargo".to_owned(),
                    note: Some("already".to_owned()),
                }],
                releases: vec!["v0.1.0".to_owned()],
            })
            .awaiting_bootstrap(vec!["demo-new".to_owned()])
            .allowed(vec![publish::Exemption {
                check: publish::Check::WorkflowChange,
                reason: "allowed in test".to_owned(),
            }])
            .proof(vec![
                ProofRow::Skipped {
                    check: ReleaseCheck::Trust,
                    variable: "VERCTL_OWNER_TOKEN",
                },
                ProofRow::Notice {
                    check: ReleaseCheck::Registry,
                    message: "new crate pending".to_owned(),
                },
                ProofRow::Failed {
                    check: ReleaseCheck::Registry,
                    message: "missing owner".to_owned(),
                },
            ])
            .steps(vec![
                StepRow::new("verify", None, "verify", StepOutcome::Ran),
                StepRow::new(
                    "sync",
                    Some("demo".to_owned()),
                    "released",
                    StepOutcome::Already,
                ),
            ])
            .build(),
        dry_run: true,
        notices: Vec::new(),
        trust: Vec::new(),
    };
    assert_eq!(bootstrap.outcome(), Outcome::Error);
    assert_snapshot!("release_report_bootstrap", render_pretty(&bootstrap));
}

#[test]
fn release_report_covers_deferred_and_crates_reports() {
    let deferred = ReleaseReport {
        run: Run::builder()
            .outcome(PublishOutcome::DeferredToOidc)
            .published(publish::Summary {
                packages: vec![publish::Row {
                    name: "demo-new".to_owned(),
                    version: "0.0.1".to_owned(),
                    via: "cargo".to_owned(),
                    note: None,
                }],
                releases: vec!["v0.0.1".to_owned()],
            })
            .proof(vec![ProofRow::Skipped {
                check: ReleaseCheck::Trust,
                variable: "VERCTL_OWNER_TOKEN",
            }])
            .steps(vec![StepRow::new(
                "verify",
                None,
                "verify",
                StepOutcome::Ran,
            )])
            .build(),
        dry_run: false,
        notices: Vec::new(),
        trust: vec![first_publish::Row {
            name: "demo-new".to_owned(),
            state: first_publish::State::Added,
        }],
    };
    assert_eq!(deferred.outcome(), Outcome::Success);
    assert_snapshot!("release_report_deferred", render_pretty(&deferred));

    let empty_crates = CratesReport { crates: Vec::new() };
    assert_eq!(empty_crates.outcome(), Outcome::Success);
    assert_eq!(render_pretty(&empty_crates), "no-op  no crate to handle\n");

    let populated_crates = CratesReport {
        crates: vec![
            first_publish::Row {
                name: "demo-a".to_owned(),
                state: first_publish::State::Added,
            },
            first_publish::Row {
                name: "demo-b".to_owned(),
                state: first_publish::State::Failed {
                    message: "403 forbidden".to_owned(),
                },
            },
        ],
    };
    assert_eq!(populated_crates.outcome(), Outcome::Error);
    assert_snapshot!("crates_report_populated", render_pretty(&populated_crates));
}

#[rstest]
#[case::empty(Vec::new(), "files  none\n")]
#[case::files(vec!["README.md".to_owned()], "file  README.md\n")]
fn render_and_ci_reports_format_cleanly(#[case] files: Vec<String>, #[case] expected: &str) {
    assert_eq!(render_pretty(&RenderReport { files }), expected);
    let ci = CiReport {
        plan: CiPlan {
            matrix: CiMatrix {
                include: vec![CiJob {
                    id: "verify".to_owned(),
                    name: "verify".to_owned(),
                    machine: "linux".to_owned(),
                    labels: vec!["ubuntu-latest".to_owned()],
                }],
            },
        },
    };
    assert_eq!(
        render_pretty(&ci),
        indoc! {"
            ┌────────┬───────────────┐
            │ check  ┆ runs-on       │
            ╞════════╪═══════════════╡
            │ verify ┆ ubuntu-latest │
            └────────┴───────────────┘
        "}
    );
}
