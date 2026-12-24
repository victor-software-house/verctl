//! Full CLI surface snapshot suite (`--help`, `skill`, and `describe`) for
//! `ver`.

use ctl_fixture::{SurfaceRunner, surface_snapshot_tests};

surface_snapshot_tests! {
    app: verctl::app(),
    runner: SurfaceRunner::builder()
        .binary(env!("CARGO_BIN_EXE_ver"))
        .redact_version(env!("CARGO_PKG_VERSION"))
        .build(),
}
