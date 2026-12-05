use super::{MISE_ENV_MARKERS, github_server_url_from, in_ci_from, is_in_mise_from};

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
