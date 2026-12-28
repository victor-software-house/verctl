use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ctl_core::{
    cache::{Cache, CachePolicy, Clock},
    forge::Token,
};
use rstest::rstest;

use super::{
    EventPayload, MISE_ENV_MARKERS, github_server_url_from, in_ci_from, is_in_mise_from,
    queued_pull_request, try_env_token_with_cache,
};

#[derive(Clone)]
struct ManualClock(Arc<Mutex<Instant>>);

impl ManualClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    fn advance(&self, delta: Duration) {
        let mut guard = self.0.lock().expect("clock lock");
        *guard += delta;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.0.lock().expect("clock lock")
    }
}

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

#[rstest]
#[case::all_absent(None, None, None, None)]
#[case::github_token_wins(
    Some("ghp_primary"),
    Some("ghp_secondary"),
    Some("false"),
    Some("ghp_primary")
)]
#[case::gh_token_fallback_when_github_token_blank(
    Some("   "),
    Some("ghp_secondary"),
    Some("false"),
    Some("ghp_secondary")
)]
fn try_env_token_resolves_env_without_running_command(
    #[case] github_token: Option<&str>,
    #[case] gh_token: Option<&str>,
    #[case] token_cmd: Option<&str>,
    #[case] expected: Option<&str>,
) {
    let cache = Cache::<String, Token, _>::with_clock(CachePolicy::new(), ManualClock::new());
    let resolved =
        try_env_token_with_cache(github_token, gh_token, token_cmd, None, &cache).unwrap();
    assert_eq!(resolved.as_deref(), expected);
    assert!(cache.is_empty());
}

#[test]
fn try_env_token_caches_command_until_ttl_and_honors_override() {
    let clock = ManualClock::new();
    let cache = Cache::<String, Token, _>::with_clock(CachePolicy::new(), clock.clone());

    let err =
        try_env_token_with_cache(None, None, Some("sh -c 'exit 1'"), None, &cache).unwrap_err();
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"token command `sh` failed with status 1"
    );
    assert!(cache.is_empty(), "command failures must never be cached");

    let bad_ttl =
        try_env_token_with_cache(None, None, Some("printf %s tok"), Some("bogus"), &cache)
            .unwrap_err();
    insta::assert_snapshot!(
        format!("{bad_ttl:#}"),
        @"invalid VERCTL_GITHUB_TOKEN_CMD_TTL `bogus`: invalid cache lifetime `bogus`: expected `off`, `process`, or a duration such as `300`, `5m`, `30s`, `500ms`, or `1h`"
    );

    let cmd = r#"sh -c 'printf ghp_pid_%s "$$"'"#;
    let first = try_env_token_with_cache(None, None, Some(cmd), None, &cache)
        .unwrap()
        .expect("token from command");
    assert!(first.starts_with("ghp_pid_"), "{first}");

    let hit = try_env_token_with_cache(None, None, Some(cmd), None, &cache)
        .unwrap()
        .expect("cached token");
    assert_eq!(first, hit, "cached command must not re-spawn within TTL");

    let bypassed = try_env_token_with_cache(None, None, Some(cmd), Some("off"), &cache)
        .unwrap()
        .expect("bypassed token");
    assert!(bypassed.starts_with("ghp_pid_"), "{bypassed}");

    // Advance past the default 5-minute TTL to force a fresh lookup.
    clock.advance(CachePolicy::DEFAULT_TTL);
    let refreshed = try_env_token_with_cache(None, None, Some(cmd), None, &cache)
        .unwrap()
        .expect("refreshed token");
    assert!(refreshed.starts_with("ghp_pid_"), "{refreshed}");
}
