use super::*;

#[test]
fn open_gate_downgrades_only_post_tag_members_from_missing_to_new() {
    let mut report = Report {
        crates: vec![
            Row {
                name: "demo-core".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::Missing,
            },
            Row {
                name: "tagged-member".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::Missing,
            },
            Row {
                name: "standalone".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::Missing,
            },
            Row {
                name: "pr-only".to_owned(),
                origin: Origin::PullRequest,
                state: State::New,
            },
        ],
        gate: None,
    };
    let post_tag_members = BTreeSet::from(["demo-core".to_owned(), "pr-only".to_owned()]);
    downgrade_post_tag_workspace_members(&mut report, &post_tag_members);
    assert_eq!(report.crates[0].origin, Origin::PostTagMember);
    assert_eq!(report.crates[0].state, State::New);
    assert_eq!(report.crates[1].origin, Origin::DefaultBranch);
    assert_eq!(report.crates[1].state, State::Missing);
    assert_eq!(report.crates[2].origin, Origin::DefaultBranch);
    assert_eq!(report.crates[2].state, State::Missing);
    assert_eq!(report.crates[3].origin, Origin::PullRequest);
    assert_eq!(report.crates[3].state, State::New);
}

#[test]
fn repair_gate_downgrades_only_missing_crates_to_new() {
    let mut report = Report {
        crates: vec![
            Row {
                name: "demo-new".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::Missing,
            },
            Row {
                name: "demo-bad-version".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::NotAtZero {
                    version: "0.2.0".to_owned(),
                },
            },
            Row {
                name: "demo-bad-owner".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::Present {
                    owners: vec!["alice".to_owned()],
                    expected: Some(vec!["any-victor".to_owned()]),
                    lacking: vec!["any-victor".to_owned()],
                    trusted: Evidence::Untrusted,
                    trustpub_only: TrustpubOnly::Enforced,
                },
            },
            Row {
                name: "demo-unprotected".to_owned(),
                origin: Origin::DefaultBranch,
                state: State::Present {
                    owners: vec!["any-victor".to_owned()],
                    expected: Some(vec!["any-victor".to_owned()]),
                    lacking: Vec::new(),
                    trusted: Evidence::Untrusted,
                    trustpub_only: TrustpubOnly::Unprotected,
                },
            },
        ],
        gate: None,
    };
    downgrade_missing_crates_for_repair(&mut report);
    assert_eq!(report.crates[0].origin, Origin::DefaultBranch);
    assert_eq!(report.crates[0].state, State::New);
    assert_eq!(report.crates[0].failures(), Vec::<String>::new());
    assert_eq!(
        report.crates[0].notice().as_deref(),
        Some(
            "demo-new: not on crates.io yet; finish repairing the release and run `verctl release bootstrap demo-new`"
        )
    );
    assert!(matches!(
        report.crates[1].state,
        State::NotAtZero { ref version } if version == "0.2.0"
    ));
    assert_eq!(report.crates[2].failures().len(), 1);
    assert_eq!(report.crates[3].failures().len(), 1);
}
