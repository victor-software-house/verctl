use std::path::PathBuf;

use indoc::indoc;
use verctl::fragment::{self, Bump, Fragment, FragmentMeta, Group, PackageBump};
use verctl::prepare::PlanEntry;
use verctl::release;

use super::demo_plan;

fn demo_fragment(summary: &str, group: Option<Group>) -> Fragment {
    Fragment {
        path: PathBuf::from(format!("{summary}.md")),
        packages: vec![PackageBump {
            name: "demo".into(),
            bump: Bump::Patch,
            breaking: false,
            prerelease: None,
        }],
        summary: summary.into(),
        group,
        meta: FragmentMeta::default(),
    }
}

/// A fragment with a second paragraph, a list, and a code fence stays one
/// entry. Its wrapped first paragraph takes the period after its last line.
/// Later lines are indented under the bullet and blank lines stay blank. The
/// next fragment starts the next item of the same list.
///
/// The fixtures are a recorded fragment and the section it renders.
#[test]
fn a_multi_paragraph_fragment_stays_inside_its_entry() {
    let raw = verctl_test_support::fixture!("changelog/multi-paragraph.fragment.md").text();
    let fragment = fragment::parse_str(&raw, "multi-paragraph.md").unwrap();
    let fragments = [fragment, demo_fragment("Second", None)];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        verctl_test_support::fixture!("changelog/multi-paragraph.section.md").text()
    );
}

#[test]
fn a_section_with_no_group_stays_flat() {
    let fragments = [demo_fragment("First", None), demo_fragment("Second", None)];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        indoc! {"
            ## demo 1.0.1

            - First.
            - Second.

        "}
    );
}

#[test]
fn an_ungrouped_fragment_lands_in_the_default_group() {
    let fragments = [
        demo_fragment("Fix the parser", Some(Group::Fixed)),
        demo_fragment("Rename a flag", None),
        demo_fragment("Add a verb", Some(Group::Added)),
    ];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        indoc! {"
            ## demo 1.0.1

            ### Added

            - Add a verb.

            ### Changed

            - Rename a flag.

            ### Fixed

            - Fix the parser.

        "}
    );
}

#[test]
fn a_patch_bang_entry_lands_under_breaking_after_other_groups() {
    let mut breaking = demo_fragment("Replace a public field", None);
    breaking.packages[0].breaking = true;
    let fragments = [breaking, demo_fragment("Fix the parser", None)];
    assert_eq!(
        release::changelog_sections(&demo_plan(), &fragments).unwrap(),
        indoc! {"
            ## demo 1.0.1

            ### Changed

            - Fix the parser.

            ### Breaking

            - Replace a public field.

        "}
    );
}

/// The mark belongs to one package of the fragment, so the other package's
/// section renders the same entry as a plain one.
#[test]
fn a_patch_bang_entry_is_breaking_only_in_its_package() {
    let [demo] = demo_plan();
    let core = PlanEntry {
        name: "demo-core".into(),
        ..demo.clone()
    };
    let cli = PlanEntry {
        name: "demo-cli".into(),
        ..demo
    };
    let fragment = Fragment {
        path: PathBuf::from("split.md"),
        packages: vec![
            PackageBump {
                name: "demo-core".into(),
                bump: Bump::Patch,
                breaking: true,
                prerelease: None,
            },
            PackageBump {
                name: "demo-cli".into(),
                bump: Bump::Patch,
                breaking: false,
                prerelease: None,
            },
        ],
        summary: "Split the config type".into(),
        group: None,
        meta: FragmentMeta::default(),
    };
    assert_eq!(
        release::changelog_sections(&[core, cli], &[fragment]).unwrap(),
        indoc! {"
            ## demo-core 1.0.1

            ### Breaking

            - Split the config type.

            ## demo-cli 1.0.1

            - Split the config type.

        "}
    );
}
