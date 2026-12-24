use super::{Repo, parse_remote_on, parse_slug};

#[test]
fn parse_remote_accepts_configured_enterprise_host() {
    let expected = Repo {
        owner: "acme".to_owned(),
        name: "demo".to_owned(),
    };
    let server = "https://github.example.com";
    assert_eq!(
        parse_remote_on("https://github.example.com/acme/demo.git", server).unwrap(),
        expected
    );
    assert_eq!(
        parse_remote_on("git@github.example.com:acme/demo.git", server).unwrap(),
        expected
    );
    assert_eq!(
        parse_remote_on("ssh://git@github.example.com/acme/demo.git", server).unwrap(),
        expected
    );
    assert_eq!(
        parse_remote_on("https://github.com/acme/demo.git", server).unwrap(),
        expected
    );
}

#[test]
fn parse_remote_refuses_other_hosts() {
    let error = parse_remote_on(
        "https://gitlab.example.com/acme/demo.git",
        "https://github.example.com",
    )
    .unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"origin is not GitHub (gitlab.example.com)"
    );
}

#[test]
fn repo_formats_as_owner_slash_name() {
    let repo = Repo {
        owner: "acme".to_owned(),
        name: "demo".to_owned(),
    };
    assert_eq!(repo.to_string(), "acme/demo");
}

#[test]
fn parse_slug_rejects_malformed_repository_name() {
    let error = parse_slug("not-a-slug").unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"GITHUB_REPOSITORY must be owner/name");
}
