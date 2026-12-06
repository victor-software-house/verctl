use indoc::indoc;

use super::section_versions;

#[test]
fn a_section_is_read_by_the_version_its_heading_ends_with() {
    let versions = section_versions(indoc! {"
        # Changelog

        ## demo 1.2.0

        ## 1.1.0

        ## Unreleased
    "});
    let versions: Vec<String> = versions.iter().map(ToString::to_string).collect();
    assert_eq!(versions, ["1.1.0", "1.2.0"]);
}

#[test]
fn dated_and_compare_linked_headings_extract_their_versions() {
    let versions = section_versions(indoc! {"
        # Changelog

        ## demo [1.4.0-rc.2](https://github.com/org/repo/compare/v1.4.0-rc.1...v1.4.0-rc.2) - 2026-12-06

        ## [1.3.0](https://github.com/org/repo/compare/v1.2.0...v1.3.0) - 2026-12-05

        ## demo 1.2.0 - 2026-12-04

        ## 1.1.0 - 2026-12-03

        ## demo [1.0.1](https://github.com/org/repo/compare/v1.0.0...v1.0.1)

        ## Unreleased
    "});
    let versions: Vec<String> = versions.iter().map(ToString::to_string).collect();
    assert_eq!(versions, ["1.0.1", "1.1.0", "1.2.0", "1.3.0", "1.4.0-rc.2"]);
}
