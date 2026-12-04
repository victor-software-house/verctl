use super::github_server_url_from;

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
