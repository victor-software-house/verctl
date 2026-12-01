//! Exports the Rust target triple Cargo compiles verctl for as the
//! compile-time variable `BUILD_TARGET`, so `release asset --prebuilt-self`
//! packs the running verctl only for a target of that triple.

use std::env;

fn main() -> Result<(), env::VarError> {
    let target = env::var("TARGET")?;
    println!("cargo::rustc-env=BUILD_TARGET={target}");
    println!("cargo::rerun-if-changed=build.rs");
    Ok(())
}
