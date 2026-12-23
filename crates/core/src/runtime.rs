use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};

/// Shared environment variables, event payload helpers, and `$GITHUB_OUTPUT`.
pub mod env;
/// The IMF-fixdate a registry gives for a retry.
pub mod http_date;
/// Lookups outside the commit, and the error for one that could not run.
pub mod lookup;
/// Running external commands with scrubbed credentials.
pub mod process;
/// Registry and owner token parsing and environment binding.
pub mod registry_token;
/// GitHub repository slug and remote URL parsing.
pub mod repo;
/// Draft Release stop-record codec.
pub mod stop;

/// A file's bytes, or `None` when the file does not exist.
///
/// # Errors
///
/// Returns an error when the file exists but cannot be read.
pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// Encodes `bytes` as a lowercase hexadecimal string.
#[must_use]
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
