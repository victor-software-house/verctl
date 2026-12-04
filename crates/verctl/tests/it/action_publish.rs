//! The publish action must not fetch. `verctl release` owns that, with tests.
//! The Version PR action leaves the title and commit message to verctl.
//! Every action passes settings as `VERCTL_*` variables and runs the bare verb.
//! Every action is YAML that GitHub can load.

use std::fs;

use ctl_core::input::Input;

use crate::common;

fn read_action(relative: &str) -> String {
    fs::read_to_string(common::repo_root().join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

#[test]
fn publish_action_does_not_fetch() {
    let action = read_action("actions/publish/action.yml");
    assert!(
        !action.contains("git fetch"),
        "fetch belongs in verctl release, not untested bash: {action}"
    );
}

#[test]
fn publish_action_does_not_use_bearer() {
    let action = read_action("actions/publish/action.yml");
    let lower = action.to_ascii_lowercase();
    assert!(
        !lower.contains("bearer"),
        "GitHub git HTTPS does not accept Bearer: {action}"
    );
}

#[test]
fn publish_action_passes_the_default_branch() {
    let action = read_action("actions/publish/action.yml");
    assert!(action.contains("VERCTL_DEFAULT_BRANCH"), "{action}");
}

/// An empty title or commit message reaches verctl as an empty variable.
/// verctl reads it as unset, so one place owns the default.
#[test]
fn version_pr_action_leaves_the_title_to_verctl() {
    let version_pr = read_action("actions/version-pr/action.yml");
    assert!(
        !version_pr.contains(r#"default: "chore(release): version packages""#),
        "{version_pr}"
    );
}

/// verctl reads every flag from `VERCTL_<LONG>`, so no action rebuilds argv in
/// bash or restates verctl's default config path.
#[test]
fn actions_set_variables_and_run_the_bare_verb() {
    let version_pr = read_action("actions/version-pr/action.yml");
    let action = read_action("actions/publish/action.yml");
    let asset = read_action("actions/asset/action.yml");
    for (source, verb) in [
        (&version_pr, "run: exec verctl version --pr\n"),
        (&action, "run: exec verctl release\n"),
        (&asset, "run: exec verctl release asset\n"),
    ] {
        assert!(source.contains(verb), "{source}");
        assert!(!source.contains("extra=("), "{source}");
        assert!(!source.contains(r#"-c ""#), "{source}");
        assert!(!source.contains("default: .ctl/ver.yaml"), "{source}");
        assert!(!source.contains("default: .config/ver.toml"), "{source}");
    }
}

/// GitHub refuses an action whose metadata is not YAML, and actionlint reads
/// only workflows. An unquoted `: ` in a description broke the Version PR
/// action at "Set up job" for every consumer of v0.4.6 to v0.4.8.
#[test]
fn every_action_is_yaml() {
    for name in [
        "actions/publish/action.yml",
        "actions/version-pr/action.yml",
        "actions/asset/action.yml",
    ] {
        let action = read_action(name);
        let parsed: serde_json::Value = Input::new(name, &action)
            .parse()
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(parsed["runs"].is_object(), "{name}: {parsed}");
    }
}
