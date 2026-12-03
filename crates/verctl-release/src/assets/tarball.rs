//! Pure-Rust deterministic gzipped tarball writer for `format: tar.gz`
//! release and vendored assets.
//!
//! Writes `.tar.gz` archives in-process using the workspace `flate2` and `tar`
//! crates with preserved Unix executable bits (`0755` vs `0644`), deterministic
//! header metadata (`mtime = 0`, `uid = 0`, `gid = 0`), symlink rejection, and
//! atomic file replacement via [`NamedTempFile`].

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use flate2::Compression;
use flate2::write::GzEncoder;
use tar::{Builder, EntryType, Header};
use tempfile::NamedTempFile;

/// Writes `archive` as a `.tar.gz` archive containing `entries` from `dir`.
///
/// Entries preserve caller order; directories are expanded recursively in
/// sorted order including their directory headers, matching `tar czf -C dir`.
/// Symlinks are rejected.
pub(super) fn write_tar_gz(archive: &Path, dir: &Path, entries: &[String]) -> Result<()> {
    let parent = archive.parent().context("tarball archive parent")?;
    let mut temp = NamedTempFile::new_in(parent)
        .with_context(|| format!("create temp tarball in {}", parent.display()))?;
    {
        let encoder = GzEncoder::new(temp.as_file_mut(), Compression::default());
        let mut builder = Builder::new(encoder);
        for entry in entries {
            let normalized = entry.trim_start_matches("./");
            let full = dir.join(normalized);
            append_entry(&mut builder, &full, normalized)?;
        }
        let encoder = builder.into_inner().context("finish tar archive")?;
        encoder.finish().context("finish gzip stream")?;
    }
    temp.as_file_mut().flush()?;
    temp.persist(archive)
        .map_err(|error| error.error)
        .with_context(|| format!("write {}", archive.display()))?;
    Ok(())
}

fn append_entry<W: Write>(builder: &mut Builder<W>, path: &Path, archive_name: &str) -> Result<()> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("tar refuses symlink {}", path.display());
    }
    if meta.is_file() {
        let mode = if (meta.permissions().mode() & 0o111) != 0 {
            0o755
        } else {
            0o644
        };
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_size(meta.len());
        header.set_mode(mode);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_cksum();
        let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        builder
            .append_data(&mut header, archive_name, &mut file)
            .with_context(|| format!("append tar entry {archive_name}"))?;
        return Ok(());
    }
    if meta.is_dir() {
        let dir_name = if archive_name.ends_with('/') {
            archive_name.to_owned()
        } else {
            format!("{archive_name}/")
        };
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        header.set_cksum();
        builder
            .append_data(&mut header, &dir_name, io::empty())
            .with_context(|| format!("append tar directory {dir_name}"))?;

        let mut children: Vec<_> = fs::read_dir(path)
            .with_context(|| format!("read directory {}", path.display()))?
            .collect::<Result<Vec<_>, _>>()
            .with_context(|| format!("list directory {}", path.display()))?;
        children.sort_by_key(fs::DirEntry::file_name);
        for child in children {
            let child_name = child
                .file_name()
                .into_string()
                .map_err(|raw| anyhow!("non-UTF-8 path {}", raw.display()))?;
            let next_archive = format!("{dir_name}{child_name}");
            append_entry(builder, &child.path(), &next_archive)?;
        }
        return Ok(());
    }
    bail!(
        "tar entry {} is neither a regular file nor a directory",
        path.display()
    )
}

#[cfg(test)]
mod tests;
