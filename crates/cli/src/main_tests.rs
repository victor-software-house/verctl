use clap::CommandFactory;
use ctl_core::parser;
use rstest::rstest;
use semver::Version;
use verctl::cli::Cli;

use super::{app, require_version};

#[test]
fn cli_debug_assert() {
    parser::verify::<Cli>();
    let _ = Cli::command();
    app().verify_skill().unwrap();
}

/// A verctl at or past the minimum runs, and without a minimum any version
/// passes. A candidate orders below its stable release.
#[rstest]
#[case::equal("0.8.6-rc.14", Some("0.8.6-rc.14"))]
#[case::newer_rc("0.8.6-rc.15", Some("0.8.6-rc.14"))]
#[case::stable_beats_rc("0.8.6", Some("0.8.6-rc.14"))]
#[case::newer_minor("0.9.0", Some("0.8.6-rc.14"))]
#[case::no_minimum("0.0.1", None)]
fn min_version_allows_current_or_newer(#[case] own: &str, #[case] minimum: Option<&str>) {
    let minimum = minimum.map(|raw| Version::parse(raw).unwrap());
    require_version(own, minimum.as_ref()).unwrap();
}

/// An older verctl fails naming both versions. A candidate orders below its
/// stable release, and candidate numbers compare as numbers.
#[rstest]
#[case::prev_rc("0.8.6-rc.13", "0.8.6-rc.14")]
#[case::single_digit_rc("0.8.6-rc.9", "0.8.6-rc.14")]
#[case::older_patch("0.8.5", "0.8.6-rc.14")]
#[case::rc_below_stable("0.8.6-rc.14", "0.8.6")]
fn min_version_rejects_older(#[case] own: &str, #[case] minimum: &str) {
    let minimum_ver = Version::parse(minimum).unwrap();
    let error = require_version(own, Some(&minimum_ver)).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "verctl {own} is older than {minimum}, the minimum this release workflow needs: move the verctl pin and the workflow ref together"
        )
    );
}
