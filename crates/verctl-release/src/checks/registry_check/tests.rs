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
    downgrade_unbootstrappable_workspace_members(&mut report, &post_tag_members);
    assert_eq!(report.crates[0].origin, Origin::PostTagMember);
    assert_eq!(report.crates[0].state, State::New);
    assert_eq!(report.crates[1].origin, Origin::DefaultBranch);
    assert_eq!(report.crates[1].state, State::Missing);
    assert_eq!(report.crates[2].origin, Origin::DefaultBranch);
    assert_eq!(report.crates[2].state, State::Missing);
    assert_eq!(report.crates[3].origin, Origin::PullRequest);
    assert_eq!(report.crates[3].state, State::New);
}
