use super::{
    EventPayload, MISE_ENV_MARKERS, github_server_url_from, in_ci_from, is_in_mise_from,
    queued_pull_request, try_env_token_with,
};

#[test]
fn github_server_url_defaults_to_github_com() {
    assert_eq!(github_server_url_from(None), "https://github.com");
    assert_eq!(github_server_url_from(Some("")), "https://github.com");
    assert_eq!(github_server_url_from(Some("   ")), "https://github.com");
    assert_eq!(github_server_url_from(Some("///")), "https://github.com");
}

#[test]
fn github_server_url_trims_whitespace_and_trailing_slashes() {
    assert_eq!(
        github_server_url_from(Some("https://github.example.com")),
        "https://github.example.com"
    );
    assert_eq!(
        github_server_url_from(Some("  https://github.example.com///  ")),
        "https://github.example.com"
    );
}

#[test]
fn in_ci_detects_ci_and_github_actions_values() {
    assert!(!in_ci_from(None, None));
    assert!(!in_ci_from(Some(""), Some("")));
    assert!(!in_ci_from(Some("   "), Some("false")));
    assert!(!in_ci_from(Some("false"), None));
    assert!(!in_ci_from(Some("FALSE"), Some("0")));
    assert!(!in_ci_from(Some("0"), None));

    assert!(in_ci_from(Some("true"), None));
    assert!(in_ci_from(Some("1"), None));
    assert!(in_ci_from(None, Some("true")));
    assert!(in_ci_from(Some("false"), Some("TRUE")));
    assert!(in_ci_from(Some("0"), Some(" true ")));
}

#[test]
fn is_in_mise_detects_each_marker_and_ignores_blank_values() {
    assert!(!is_in_mise_from(|_| None));
    assert!(!is_in_mise_from(|_| Some("   ".to_owned())));
    for marker in MISE_ENV_MARKERS {
        assert!(
            is_in_mise_from(|key| (key == marker).then(|| "1".to_owned())),
            "{marker}"
        );
    }
}

#[test]
fn event_payload_parses_pull_request_merge_group_and_default_branch() {
    let pr = EventPayload::parse(
        r#"{"pull_request":{"number":59,"labels":[{"name":"stale"}]},"repository":{"default_branch":"main"}}"#,
    )
    .expect("parse pull_request payload");
    assert_eq!(pr.pull_request_number(), Some(59));
    assert!(!pr.is_merge_group());
    assert_eq!(pr.queued_pull_request(), None);
    assert_eq!(pr.default_branch(), Some("main"));

    let mg = EventPayload::parse(
        r#"{"merge_group":{"head_ref":"refs/heads/gh-readonly-queue/main/pr-59-0123456789abcdef"},"repository":{"default_branch":""}}"#,
    )
    .expect("parse merge_group payload");
    assert_eq!(mg.pull_request_number(), None);
    assert!(mg.is_merge_group());
    assert_eq!(mg.queued_pull_request(), Some(59));
    assert_eq!(mg.default_branch(), None);

    assert_eq!(
        queued_pull_request("refs/heads/gh-readonly-queue/release/v1/pr-42-abcdef"),
        Some(42)
    );
    assert_eq!(queued_pull_request("refs/heads/main"), None);
}

#[test]
fn try_env_token_propagates_command_failure_and_caches_successful_command() {
    assert_eq!(try_env_token_with(None, None, None).unwrap(), None);
    assert_eq!(
        try_env_token_with(Some("ghp_primary"), Some("ghp_secondary"), Some("false")).unwrap(),
        Some("ghp_primary".to_owned())
    );
    assert_eq!(
        try_env_token_with(Some(""), Some("ghp_secondary"), Some("false")).unwrap(),
        Some("ghp_secondary".to_owned())
    );

    let err = try_env_token_with(None, None, Some("sh -c 'exit 1'")).unwrap_err();
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"token command `sh` failed with status 1"
    );

    let cmd = r#"sh -c 'printf ghp_pid_%s "$$"'"#;
    let first = try_env_token_with(None, None, Some(cmd))
        .unwrap()
        .expect("token from command");
    assert!(first.starts_with("ghp_pid_"), "{first}");
    let second = try_env_token_with(None, None, Some(cmd))
        .unwrap()
        .expect("cached token");
    assert_eq!(first, second, "cached command must not re-spawn");
}
