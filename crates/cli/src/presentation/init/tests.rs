use ctl_core::{
    format,
    prelude::{ColorMode, View},
};
use indoc::formatdoc;
use serde_json::Value;

use super::{InitFileRow, InitNextStepRow, InitPackageRow, InitReport};
use crate::presentation::Report;

/// `InitReport` renders packages, reconciled files, and next steps in pretty
/// output, while keeping JSON free of ANSI escapes under `ColorMode::Always`.
#[test]
fn init_report_renders_tables_and_plain_json() {
    let report = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: Some("example-org/sample".to_owned()),
        packages: vec![InitPackageRow {
            name: "sample".to_owned(),
            version: "0.1.0".to_owned(),
            via: "cargo".to_owned(),
        }],
        files: vec![InitFileRow {
            path: ".config/ver.toml".to_owned(),
            action: "create".to_owned(),
            detail: "verctl config".to_owned(),
        }],
        written: vec![".config/ver.toml".to_owned()],
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: false,
        cancelled: false,
        notices: Vec::new(),
        next_steps: vec![InitNextStepRow {
            label: "verify".to_owned(),
            command: "ver check".to_owned(),
        }],
        rendered_interactively: false,
    });
    let pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&report)
        .expect("pretty");
    assert_ne!(pretty.text().trim(), "");

    let json = View::new(&format::JSON, ColorMode::Always)
        .capture(&report)
        .expect("json");
    assert!(!json.text().contains('\x1b'));
    let value: Value = serde_json::from_str(json.text()).expect("JSON");
    assert_eq!(value["packages"][0]["name"], "sample");
    assert_eq!(value["written"][0], ".config/ver.toml");
    assert_eq!(value["next_steps"][0]["command"], "ver check");
}

#[test]
fn init_report_renders_cancelled_dry_run_and_interactive_modes() {
    let cancelled = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: None,
        packages: Vec::new(),
        files: Vec::new(),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: true,
        cancelled: true,
        notices: Vec::new(),
        next_steps: vec![InitNextStepRow {
            label: "skipped".to_owned(),
            command: "ver check".to_owned(),
        }],
        rendered_interactively: false,
    });
    let cancelled_pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&cancelled)
        .expect("cancelled pretty");
    assert_eq!(
        cancelled_pretty.text(),
        formatdoc! {"
              root  /repo
            status  canceled
        "},
    );

    let dry_run = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: None,
        packages: Vec::new(),
        files: Vec::new(),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: true,
        cancelled: false,
        notices: Vec::new(),
        next_steps: Vec::new(),
        rendered_interactively: false,
    });
    let dry_pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&dry_run)
        .expect("dry run pretty");
    assert_eq!(
        dry_pretty.text(),
        formatdoc! {"
               root  /repo
            dry-run  nothing written
        "},
    );

    let interactive = Report::Init(InitReport {
        root: "/repo".to_owned(),
        remote: None,
        packages: Vec::new(),
        files: Vec::new(),
        written: Vec::new(),
        skipped: Vec::new(),
        unchanged: Vec::new(),
        dry_run: false,
        cancelled: false,
        notices: Vec::new(),
        next_steps: Vec::new(),
        rendered_interactively: true,
    });
    let interactive_pretty = View::new(&format::PRETTY, ColorMode::Never)
        .width(80)
        .capture(&interactive)
        .expect("interactive pretty");
    assert_eq!(interactive_pretty.text().trim(), "");
}
