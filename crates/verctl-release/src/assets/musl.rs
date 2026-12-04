//! Stock musl toolchain preparation and C compiler environment setup.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::{env, fs};

use anyhow::{Context, Result};
use verctl_core::asset_rules::is_musl_triple;
use verctl_core::process;

use super::{BUILD_TIMEOUT, strings};

const MUSL_CC: &str = "musl-gcc";
const MUSL_APT_UPDATE: &[&str] = &["sudo", "apt-get", "update", "--quiet"];
const MUSL_APT_INSTALL: &[&str] = &[
    "sudo",
    "apt-get",
    "install",
    "--yes",
    "--quiet",
    "--no-install-recommends",
    "musl-tools",
];

/// Installs `musl-tools` when `triple` targets musl and `musl-gcc` is absent
/// from `PATH`.
pub(super) fn ensure_tools(triple: &str) -> Result<()> {
    if !is_musl_triple(triple) || command_in_path(MUSL_CC) {
        return Ok(());
    }
    let update = strings(MUSL_APT_UPDATE);
    process::run_inherit(&update, BUILD_TIMEOUT).context("assets.prepare (apt-get update)")?;
    let install = strings(MUSL_APT_INSTALL);
    process::run_inherit(&install, BUILD_TIMEOUT).context("assets.prepare (install musl-tools)")
}

/// The `CC_<triple>` variable set for a stock musl build so `cc-rs` build
/// scripts (such as `aws-lc-sys` and `ring`) compile with `musl-gcc`.
/// Returns `None` for non-musl triples or when the variable is already set in
/// the process environment.
pub(super) fn cc_env(triple: &str) -> Option<(String, &'static str)> {
    if !is_musl_triple(triple) {
        return None;
    }
    let key = format!("CC_{}", triple.replace('-', "_"));
    env::var_os(&key).is_none().then_some((key, MUSL_CC))
}

fn command_in_path(program: &str) -> bool {
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|dir| is_executable(&dir.join(program)))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
