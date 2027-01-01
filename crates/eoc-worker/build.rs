use std::env;
use std::error::Error;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

fn sources(path: &Path, hash: &mut DefaultHasher) -> std::io::Result<()> {
    if path.is_dir() {
        let mut children = fs::read_dir(path)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()?;
        children.sort();
        for child in children {
            if child.is_dir() || child.extension().is_some_and(|s| s == "rs") {
                sources(&child, hash)?;
            }
        }
    } else {
        path.hash(hash);
        fs::read(path)?.hash(hash);
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut hash = DefaultHasher::new();
    for key in ["TARGET", "PROFILE"] {
        env::var(key)?.hash(&mut hash);
    }
    // The static C library links another C runtime than the worker of the same release.
    let features = env::var("CARGO_CFG_TARGET_FEATURE")?;
    for feature in features.split(',').filter(|name| *name != "crt-static") {
        feature.hash(&mut hash);
    }
    env::var_os("CARGO_FEATURE_ISOLATION_PROBE").hash(&mut hash);
    for path in [
        "../../Cargo.toml",
        "../../Cargo.lock",
        "../../rust-toolchain.toml",
        "../eoc-model/Cargo.toml",
        "../eoc-model/src",
        "../eoc-table/Cargo.toml",
        "../eoc-table/src",
        "../eoc-show/Cargo.toml",
        "../eoc-show/src",
        "../eoc-io/Cargo.toml",
        "../eoc-io/src",
        "../eoc-render/Cargo.toml",
        "../eoc-render/src",
        "../eoc-text/Cargo.toml",
        "../eoc-text/src",
        "../eoc-doc/Cargo.toml",
        "../eoc-doc/src",
        "../eoc-export/Cargo.toml",
        "../eoc-export/src",
        "../eoc/Cargo.toml",
        "../eoc/src",
        "Cargo.toml",
        "build.rs",
        "src",
    ] {
        println!("cargo::rerun-if-changed={path}");
        sources(Path::new(path), &mut hash)?;
    }
    fs::write(
        Path::new(&env::var_os("OUT_DIR").ok_or(env::VarError::NotPresent)?).join("build-id"),
        hash.finish().to_le_bytes(),
    )?;
    Ok(())
}
