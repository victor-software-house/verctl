//! The publish action must not fetch. `verctl release` owns that, with tests.
//! The Version PR action leaves the title and commit message to verctl.
//! Every action passes settings as `VERCTL_*` variables and runs the bare verb.
//! Every action is YAML that GitHub can load.

use ctl_core::input::Input;

// ast-grep-ignore: include-parent-path (TODO(`VER-171`))
const ACTION: &str = include_str!("../../../actions/publish/action.yml");
// ast-grep-ignore: include-parent-path (TODO(`VER-171`))
const VERSION_PR: &str = include_str!("../../../actions/version-pr/action.yml");
// ast-grep-ignore: include-parent-path (TODO(`VER-171`))
const ASSET: &str = include_str!("../../../actions/asset/action.yml");

#[test]
fn publish_action_does_not_fetch() {
    assert!(
        !ACTION.contains("git fetch"),
        "fetch belongs in verctl release, not untested bash: {ACTION}"
    );
}

#[test]
fn publish_action_does_not_use_bearer() {
    let lower = ACTION.to_ascii_lowercase();
    assert!(
        !lower.contains("bearer"),
        "GitHub git HTTPS does not accept Bearer: {ACTION}"
    );
}

#[test]
fn publish_action_passes_the_default_branch() {
    assert!(ACTION.contains("VERCTL_DEFAULT_BRANCH"), "{ACTION}");
}

/// An empty title or commit message reaches verctl as an empty variable.
/// verctl reads it as unset, so one place owns the default.
#[test]
fn version_pr_action_leaves_the_title_to_verctl() {
    assert!(
        !VERSION_PR.contains(r#"default: "chore(release): version packages""#),
        "{VERSION_PR}"
    );
}

/// verctl reads every flag from `VERCTL_<LONG>`, so no action rebuilds argv in
/// bash or restates verctl's default config path.
#[test]
fn actions_set_variables_and_run_the_bare_verb() {
    for (action, verb) in [
        (VERSION_PR, "run: exec verctl version --pr\n"),
        (ACTION, "run: exec verctl release\n"),
        (ASSET, "run: exec verctl release asset\n"),
    ] {
        assert!(action.contains(verb), "{action}");
        assert!(!action.contains("extra=("), "{action}");
        assert!(!action.contains("-c \""), "{action}");
        assert!(!action.contains("default: .ctl/ver.yaml"), "{action}");
    }
}

/// GitHub refuses an action whose metadata is not YAML, and actionlint reads
/// only workflows. An unquoted `: ` in a description broke the Version PR
/// action at "Set up job" for every consumer of v0.4.6 to v0.4.8.
#[test]
fn every_action_is_yaml() {
    for (name, action) in [
        ("actions/publish/action.yml", ACTION),
        ("actions/version-pr/action.yml", VERSION_PR),
        ("actions/asset/action.yml", ASSET),
    ] {
        let parsed: serde_json::Value = Input::new(name, action)
            .parse()
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(parsed["runs"].is_object(), "{name}: {parsed}");
    }
}
