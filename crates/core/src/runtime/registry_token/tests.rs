use rstest::rstest;

use super::RegistryToken;

#[test]
fn both_tokens_fail_and_name_both_variables() {
    let error = RegistryToken::resolve(
        Some("from-secret".into()),
        Some("from-trusted".into()),
        "CARGO_REGISTRY_TOKEN",
    )
    .expect_err("both set");
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"VERCTL_REGISTRY_TOKEN and VERCTL_TRUSTED_PUBLISHING_TOKEN are both set: use OIDC trusted publishing for crates.io in CI, or set only VERCTL_REGISTRY_TOKEN locally or for a non-crates.io registry"
    );
}

#[rstest]
#[case(Some("t0ken"), None)]
#[case(None, Some("t0ken"))]
fn either_token_goes_under_the_named_variable(
    #[case] secret: Option<&str>,
    #[case] trusted: Option<&str>,
) {
    let token = RegistryToken::resolve(
        secret.map(str::to_owned),
        trusted.map(str::to_owned),
        "CARGO_REGISTRIES_DEMO_TOKEN",
    )
    .expect("one token")
    .expect("set");
    assert_eq!(token.env(), ("CARGO_REGISTRIES_DEMO_TOKEN", "t0ken"));
}

#[test]
fn no_token_is_none() {
    assert_eq!(
        RegistryToken::resolve(None, None, "CARGO_REGISTRY_TOKEN").expect("none"),
        None
    );
}

/// Under `--new` both tokens resolve: a crate that is created gets the
/// registry token, and every other upload the trusted one.
#[test]
fn new_gives_each_upload_its_token() {
    let token = RegistryToken::resolve_new(
        Some("secr3t".into()),
        Some("trust3d".into()),
        "CARGO_REGISTRY_TOKEN",
    )
    .expect("both");
    assert!(token.has_trusted_publishing());
    assert_eq!(token.creation_env(), ("CARGO_REGISTRY_TOKEN", "secr3t"));
    assert_eq!(token.env(), ("CARGO_REGISTRY_TOKEN", "trust3d"));
    let alone = RegistryToken::resolve_new(Some("secr3t".into()), None, "NODE_AUTH_TOKEN")
        .expect("registry token alone");
    assert!(!alone.has_trusted_publishing());
    assert_eq!(alone.creation_env(), ("NODE_AUTH_TOKEN", "secr3t"));
    assert_eq!(alone.env(), ("NODE_AUTH_TOKEN", "secr3t"));
}

/// Without `--new`, both tokens still fail.
#[test]
fn both_tokens_still_fail_without_new() {
    let error =
        RegistryToken::resolve(Some("secr3t".into()), Some("trust3d".into()), "X").unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"VERCTL_REGISTRY_TOKEN and VERCTL_TRUSTED_PUBLISHING_TOKEN are both set: use OIDC trusted publishing for crates.io in CI, or set only VERCTL_REGISTRY_TOKEN locally or for a non-crates.io registry"
    );
}

/// `--new` without the registry token fails naming the variable and local
/// bootstrap, whether or not a trusted token is set, and never names a token's
/// value.
#[rstest]
#[case(None)]
#[case(Some("trust3d"))]
fn new_needs_the_registry_token(#[case] trusted: Option<&str>) {
    let error =
        RegistryToken::resolve_new(None, trusted.map(str::to_owned), "CARGO_REGISTRY_TOKEN")
            .expect_err("no registry token");
    insta::allow_duplicates! {
        insta::assert_snapshot!(
            format!("{error:#}"),
            @"--new needs VERCTL_REGISTRY_TOKEN: set it locally to the crates.io token that creates new crates (run `verctl release bootstrap` locally; CI uses OIDC trusted publishing only)"
        );
    }
}

#[test]
fn uses_static_secret_tracks_secret_presence() {
    let trusted_only = RegistryToken::resolve(None, Some("trust3d".into()), "CARGO_REGISTRY_TOKEN")
        .expect("trusted")
        .expect("set");
    assert!(!trusted_only.uses_static_secret());

    let secret_only = RegistryToken::resolve(Some("secr3t".into()), None, "CARGO_REGISTRY_TOKEN")
        .expect("secret")
        .expect("set");
    assert!(secret_only.uses_static_secret());

    let new_with_trusted = RegistryToken::resolve_new(
        Some("secr3t".into()),
        Some("trust3d".into()),
        "CARGO_REGISTRY_TOKEN",
    )
    .expect("new with trusted");
    assert!(new_with_trusted.uses_static_secret());

    let new_secret_only =
        RegistryToken::resolve_new(Some("secr3t".into()), None, "CARGO_REGISTRY_TOKEN")
            .expect("new secret only");
    assert!(new_secret_only.uses_static_secret());
}

#[test]
fn new_debug_hides_both_tokens() {
    let token = RegistryToken::resolve_new(
        Some("secr3t".into()),
        Some("trust3d".into()),
        "CARGO_REGISTRY_TOKEN",
    )
    .expect("both");
    insta::assert_snapshot!(format!("{token:?}"), @r#"RegistryToken { variable: "CARGO_REGISTRY_TOKEN", .. }"#);
}

#[test]
fn debug_hides_the_token() {
    let token = RegistryToken::resolve(Some("t0ken".into()), None, "CARGO_REGISTRY_TOKEN")
        .expect("one token")
        .expect("set");
    insta::assert_snapshot!(format!("{token:?}"), @r#"RegistryToken { variable: "CARGO_REGISTRY_TOKEN", .. }"#);
}

#[test]
fn refuse_ci_static_npm_token_allows_none_and_trusted_token() {
    use super::{in_ci, refuse_ci_static_npm_token};

    let trusted = RegistryToken::resolve(None, Some("oidc".into()), "NPM_TOKEN")
        .expect("trusted")
        .expect("set");
    refuse_ci_static_npm_token(None).expect("no token allowed");
    refuse_ci_static_npm_token(Some(&trusted)).expect("oidc token allowed");
    let static_tok = RegistryToken::resolve(Some("sec".into()), None, "NPM_TOKEN")
        .expect("static")
        .expect("set");
    if in_ci() {
        let err = refuse_ci_static_npm_token(Some(&static_tok)).expect_err("refused in ci");
        insta::assert_snapshot!(
            format!("{err:#}"),
            @"VERCTL_REGISTRY_TOKEN is not allowed for public npm uploads in CI: publish npm packages from CI with OIDC trusted publishing (grant id-token: write) and run `verctl release bootstrap` locally for new packages"
        );
    } else {
        refuse_ci_static_npm_token(Some(&static_tok)).expect("allowed locally");
    }
}
