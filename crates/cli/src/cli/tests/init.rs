use std::path::PathBuf;

use verctl_core::config::Prerelease;
use verctl_release::{
    Writes,
    init::{
        BuiltinTarget, ConfigFormat, ConflictPolicy, DetectedPackage, ExistingFiles, FileSelection,
        PackageEcosystem, PackslipMode, RepoInspection,
    },
};

use super::parse;
use crate::cli::{Command, InitArgs, InitConfigFormat, InitTarget};

fn init_from(args: &[&str]) -> InitArgs {
    let mut words = vec!["verctl", "init"];
    words.extend_from_slice(args);
    match parse(&words).expect("parse init") {
        super::Cli {
            command: Command::Init(args),
            format: _,
            color: _,
            min_version: _,
            no_mise_notice: _,
        } => args,
        _ => panic!("expected init"),
    }
}

fn sample_inspection() -> RepoInspection {
    RepoInspection {
        root: PathBuf::from("/repo"),
        is_git_repo: true,
        remote: None,
        default_branch: "main".to_owned(),
        packages: vec![DetectedPackage {
            name: "sample-cli".to_owned(),
            path: "Cargo.toml".to_owned(),
            version: Some("0.1.0".to_owned()),
            ecosystem: PackageEcosystem::Cargo,
            inferred_publisher: "cargo".to_owned(),
            inferred_registry: None,
            binaries: vec!["sample".to_owned()],
            lockfile_command: None,
            lockfile_path: None,
            workspace_members: Vec::new(),
            internal_pins: Vec::new(),
        }],
        existing: ExistingFiles::default(),
        notices: Vec::new(),
    }
}

#[test]
fn init_enum_conversions_cover_all_variants() {
    assert_eq!(
        ConfigFormat::from(InitConfigFormat::Toml),
        ConfigFormat::Toml
    );
    assert_eq!(
        ConfigFormat::from(InitConfigFormat::Yaml),
        ConfigFormat::Yaml
    );
    assert_eq!(
        ConfigFormat::from(InitConfigFormat::Jsonc),
        ConfigFormat::Jsonc
    );

    assert_eq!(
        BuiltinTarget::from(InitTarget::DarwinArm64),
        BuiltinTarget::DarwinArm64
    );
    assert_eq!(
        BuiltinTarget::from(InitTarget::LinuxX64),
        BuiltinTarget::LinuxX64
    );
    assert_eq!(
        BuiltinTarget::from(InitTarget::LinuxArm64),
        BuiltinTarget::LinuxArm64
    );
    assert_eq!(
        BuiltinTarget::from(InitTarget::LinuxX64Musl),
        BuiltinTarget::LinuxX64Musl
    );
    assert_eq!(
        BuiltinTarget::from(InitTarget::LinuxArm64Musl),
        BuiltinTarget::LinuxArm64Musl
    );
}

#[test]
fn init_args_maps_every_positive_and_negative_override() {
    let inspection = sample_inspection();
    let positive = init_from(&[
        "--config-format",
        "yaml",
        "--publisher",
        "bun",
        "--registry",
        "github",
        "--owners",
        "alice,bob",
        "--prerelease",
        "rc",
        "--targets",
        "darwin-arm64,linux-x64,linux-arm64,linux-x64-musl,linux-arm64-musl",
        "--packslip",
        "--mise",
        "--workflow",
        "--changeset",
        "--workflow-ref",
        "v0.10.0",
        "--force",
        "--dry-run",
    ]);
    assert!(positive.is_non_interactive());
    assert_eq!(positive.writes(), Writes::DryRun);
    let opts = positive.to_options(&inspection, "0.10.0-rc.8", None);
    assert_eq!(opts.config_format, ConfigFormat::Yaml);
    assert_eq!(opts.publisher_override.as_deref(), Some("bun"));
    assert_eq!(opts.registry_override.as_deref(), Some("github"));
    assert_eq!(opts.owners, vec!["alice".to_owned(), "bob".to_owned()]);
    assert_eq!(
        opts.prerelease,
        Some(Prerelease::new("rc").expect("prerelease"))
    );
    assert_eq!(opts.targets, BuiltinTarget::ALL);
    assert_eq!(opts.packslip, PackslipMode::Enabled);
    assert_eq!(opts.mise, FileSelection::Include);
    assert_eq!(opts.workflow, FileSelection::Include);
    assert_eq!(opts.changeset, FileSelection::Include);
    assert_eq!(opts.workflow_ref.as_deref(), Some("v0.10.0"));
    assert_eq!(opts.conflict_policy, ConflictPolicy::Overwrite);

    let negative = init_from(&[
        "--no-assets",
        "--no-packslip",
        "--no-mise",
        "--no-workflow",
        "--no-changeset",
    ]);
    assert!(negative.is_non_interactive());
    assert_eq!(negative.writes(), Writes::Apply);
    let neg_opts = negative.to_options(&inspection, "0.10.0-rc.8", None);
    assert_eq!(neg_opts.targets, Vec::new());
    assert!(neg_opts.asset_bin.is_none());
    assert_eq!(neg_opts.packslip, PackslipMode::Disabled);
    assert_eq!(neg_opts.mise, FileSelection::Exclude);
    assert_eq!(neg_opts.workflow, FileSelection::Exclude);
    assert_eq!(neg_opts.changeset, FileSelection::Exclude);
}

#[test]
fn init_rejects_invalid_prerelease_tag() {
    let err = parse(&["verctl", "init", "--prerelease", "RC-1"])
        .expect_err("invalid prerelease tag must fail");
    assert!(err.to_string().contains("prerelease"), "{err}");
}
