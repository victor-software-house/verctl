use std::path::Path;

use indoc::indoc;
use verctl_core::config::Config;

use super::{disallowed_repair_paths, is_release_plumbing};

#[test]
fn release_plumbing_paths_are_admitted_and_package_files_are_refused() {
    let config = Config::parse(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
    "})
    .expect("config");
    let allowed = [
        ".github/workflows/release.yml",
        ".config/ver.toml",
        ".config/ver.yaml",
        ".config/packslip.toml",
        ".config/templates/ver.jinja",
        ".config/operator/instructions.md.jinja",
        ".ctl/hakkiri.yaml",
        ".config/mise/conf.d/rust.toml",
        "mise.toml",
        "mise.lock",
        "mise.release.toml",
        "mise.ci.lock",
        "mise-tasks/release.toml",
        "tasks/ver/ver",
        "actions/publish/action.yml",
        ".copier-answers.yml",
    ];
    for path in allowed {
        assert!(is_release_plumbing(path), "expected plumbing: {path}");
    }
    let changed: Vec<String> = allowed.iter().map(|path| (*path).to_owned()).collect();
    let disallowed = disallowed_repair_paths(&changed, &config, Path::new("."));
    assert_eq!(disallowed, Vec::<String>::new());

    let rejected = [
        "Cargo.toml",
        "Cargo.lock",
        "CHANGELOG.md",
        "src/lib.rs",
        ".changeset/fix.md",
        "verctl-core/src/lib.rs",
        "package.json",
        "VERSION",
        ".config/other.toml",
        ".config/other/tool.toml",
        ".config/ver.d/extra.toml",
    ];
    let rejected_changed: Vec<String> = rejected.iter().map(|path| (*path).to_owned()).collect();
    assert_eq!(
        disallowed_repair_paths(&rejected_changed, &config, Path::new(".")),
        rejected_changed
    );
}
