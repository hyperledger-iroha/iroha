//! The adoption import stays outside every shipping path: no node, Torii
//! route, SDK or other workspace package depends on it, in any dependency kind
//! (`specs/account_id_commitment.md` section 9.3.6). Cargo's own workspace
//! metadata is the source, so a renamed or target-specific dependency counts
//! too. The metadata is read without resolving dependencies, offline.

use std::{path::Path, process::Command};

use norito::json::Value;

const PACKAGE: &str = env!("CARGO_PKG_NAME");

/// Every workspace package, with the names of the packages it depends on.
fn workspace_dependencies() -> Vec<(String, Vec<String>)> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .arg("--manifest-path")
        .arg(&manifest)
        .output()
        .expect("cargo metadata runs");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = norito::json::from_slice(&output.stdout).expect("metadata parses");
    metadata
        .get("packages")
        .and_then(Value::as_array)
        .expect("`packages`")
        .iter()
        .map(|package| {
            let name = package
                .get("name")
                .and_then(Value::as_str)
                .expect("`name`")
                .to_owned();
            let dependencies = package
                .get("dependencies")
                .and_then(Value::as_array)
                .expect("`dependencies`")
                .iter()
                .map(|dependency| {
                    dependency
                        .get("name")
                        .and_then(Value::as_str)
                        .expect("dependency `name`")
                        .to_owned()
                })
                .collect();
            (name, dependencies)
        })
        .collect()
}

#[test]
fn no_workspace_package_depends_on_the_adoption_import() {
    let packages = workspace_dependencies();
    assert!(
        packages.iter().any(|(name, _)| name == PACKAGE),
        "the adoption import is a workspace member"
    );
    assert!(
        packages.iter().any(|(name, _)| name == "irohad"),
        "the metadata lists the whole workspace"
    );
    let dependents: Vec<&str> = packages
        .iter()
        .filter(|(_, dependencies)| dependencies.iter().any(|name| name == PACKAGE))
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        dependents.is_empty(),
        "{PACKAGE} must have no dependents: {dependents:?}"
    );
}
