//! Select a registered payment workflow mutation only for this crate's unit tests.

use std::{env, fs, path::Path};

const CFG: &str = "sumeragi_sdk_mutation";
const ENV: &str = "SUMERAGI_SDK_MUTATION";
const IDS: &[&str] = &["SDK2"];

fn main() {
    println!("cargo:rustc-check-cfg=cfg(sumeragi_sdk_mutation, values(\"SDK2\"))");
    println!("cargo:rerun-if-env-changed={ENV}");
    println!("cargo:rerun-if-changed=build.rs");
    let rustflags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    assert!(
        !rustflags.contains(CFG),
        "payment mutation cfg cannot be injected through compiler flags"
    );
    if env::var_os("CARGO_FEATURE_MUTATION_TESTING").is_none() {
        return;
    }
    let Some(id) = env::var(ENV).ok().filter(|id| !id.is_empty()) else {
        return;
    };
    assert!(
        IDS.contains(&id.as_str()),
        "{ENV}={id:?}: unknown payment mutation id"
    );
    println!("cargo:rerun-if-changed=src");
    let needle = format!("{CFG} = \"{id}\"");
    assert!(
        mentions(Path::new("src"), &needle),
        "{ENV}={id}: missing registered source switch"
    );
    println!("cargo:rustc-cfg={CFG}=\"{id}\"");
    println!("cargo:warning=iroha_payment is built with mutation {id} (spec §13.4)");
}

fn mentions(directory: &Path, needle: &str) -> bool {
    let Ok(entries) = fs::read_dir(directory) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            mentions(&path, needle)
        } else {
            path.extension().is_some_and(|extension| extension == "rs")
                && fs::read_to_string(&path).is_ok_and(|source| source.contains(needle))
        }
    })
}
