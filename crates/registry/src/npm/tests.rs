mod client;
mod lifecycle;
mod pack;
mod readiness;
mod revocation;
mod session_and_trust;

use std::{
    fs::File,
    path::{Path, PathBuf},
};

use flate2::{Compression, write::GzEncoder};
use tar::{Builder, Header};

pub(super) fn make_npm_tarball(dir: &Path, filename: &str, files: &[(&str, &str)]) -> PathBuf {
    let out = dir.join(filename);
    let file = File::create(&out).unwrap();
    let gz = GzEncoder::new(file, Compression::default());
    let mut builder = Builder::new(gz);
    for (rel, body) in files {
        let mut header = Header::new_gnu();
        let bytes = body.as_bytes();
        header.set_size(u64::try_from(bytes.len()).unwrap());
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("package/{rel}"), bytes)
            .unwrap();
    }
    let gz = builder.into_inner().unwrap();
    gz.finish().unwrap();
    out
}
