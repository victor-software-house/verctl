use std::path::{Path, PathBuf};

use verctl_test_support::{SnapshotScope, Suite};

use super::{config_candidates, default_config_path};

#[test]
fn config_candidates_includes_siblings_and_legacy_path() {
    let rel = config_candidates(Path::new(".config/ver.toml"));
    assert_eq!(
        rel,
        vec![
            PathBuf::from(".config/ver.toml"),
            PathBuf::from(".config/ver.yaml"),
            PathBuf::from(".config/ver.yml"),
            PathBuf::from(".config/ver.jsonc"),
            PathBuf::from(".config/ver.json"),
            PathBuf::from(".ctl/ver.yaml"),
        ]
    );

    let abs = config_candidates(Path::new("/repo/.config/ver.toml"));
    assert_eq!(
        abs,
        vec![
            PathBuf::from("/repo/.config/ver.toml"),
            PathBuf::from("/repo/.config/ver.yaml"),
            PathBuf::from("/repo/.config/ver.yml"),
            PathBuf::from("/repo/.config/ver.jsonc"),
            PathBuf::from("/repo/.config/ver.json"),
            PathBuf::from("/repo/.ctl/ver.yaml"),
        ]
    );
}

#[test]
fn default_config_path_propagates_duplicate_stem_error() {
    let suite = Suite::new("forge-config");
    let dir = suite.scenario("duplicate-stems");
    dir.file(".config/ver.toml", "");
    dir.file(".config/ver.yaml", "");

    let err = default_config_path(dir.path()).expect_err("duplicate stems must fail");
    let _guard = SnapshotScope::new()
        .path(dir.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{err:#}"), @"<root>/.config/ver: multiple config files found: <root>/.config/ver.toml, <root>/.config/ver.yaml; keep only one");
}
