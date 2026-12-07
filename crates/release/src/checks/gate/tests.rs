use std::path::Path;

use indoc::indoc;
use rstest::rstest;
use verctl_core::config::Config;

use super::{disallowed_repair_paths, is_release_plumbing};

fn demo_config() -> Config {
    Config::parse(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
    "})
    .expect("config")
}

#[rstest]
#[case::workflow(".github/workflows/release.yml")]
#[case::ver_toml(".config/ver.toml")]
#[case::ver_yaml(".config/ver.yaml")]
#[case::packslip(".config/packslip.toml")]
#[case::template(".config/templates/ver.jinja")]
#[case::ctl_config(".ctl/hakkiri.yaml")]
#[case::mise_conf_d(".config/mise/conf.d/rust.toml")]
#[case::mise_toml("mise.toml")]
#[case::mise_lock("mise.lock")]
#[case::mise_release_toml("mise.release.toml")]
#[case::mise_ci_lock("mise.ci.lock")]
#[case::mise_tasks("mise-tasks/release.toml")]
#[case::tasks("tasks/ver/ver")]
#[case::actions("actions/publish/action.yml")]
#[case::copier_answers(".copier-answers.yml")]
fn release_plumbing_paths_are_admitted(#[case] path: &str) {
    let config = demo_config();
    assert!(is_release_plumbing(path), "expected plumbing: {path}");
    let changed = [path.to_owned()];
    let disallowed = disallowed_repair_paths(&changed, &config, Path::new("."));
    assert_eq!(disallowed, Vec::<String>::new());
}

#[rstest]
#[case::cargo_toml("Cargo.toml")]
#[case::cargo_lock("Cargo.lock")]
#[case::changelog("CHANGELOG.md")]
#[case::lib_rs("src/lib.rs")]
#[case::changeset(".changeset/fix.md")]
#[case::crate_source("verctl-core/src/lib.rs")]
#[case::package_json("package.json")]
#[case::version_file("VERSION")]
#[case::other_config(".config/other.toml")]
#[case::other_config_dir(".config/other/tool.toml")]
#[case::ver_d_dir(".config/ver.d/extra.toml")]
fn package_and_unrelated_paths_are_refused(#[case] path: &str) {
    let config = demo_config();
    let changed = [path.to_owned()];
    assert_eq!(
        disallowed_repair_paths(&changed, &config, Path::new(".")),
        changed
    );
}
