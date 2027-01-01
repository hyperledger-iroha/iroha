//! Source checks of the BGV production surface.
//!
//! Three properties of the scheme cannot be shown by running it and are
//! checked against the source instead:
//!
//! - seeded entry points, explicit-coin entry points, secret-derived probes
//!   and fault injection exist only behind the `bgv-test-fixtures` feature,
//!   and no manifest of the workspace enables that feature outside the
//!   explicit dev-dependencies of this crate and the crypto composition tests;
//! - the production dependencies of this crate are the four it documents, so
//!   no policy, node or SDK crate can be reached from it;
//! - the production path of the scheme uses no floating point and no
//!   reconstruction through `u128`.
use std::{
    fs,
    path::{Path, PathBuf},
};

const FIXTURE_FEATURE: &str = "bgv-test-fixtures";

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn workspace_root() -> PathBuf {
    crate_root()
        .parent()
        .and_then(Path::parent)
        .expect("crates/iroha_fhe lies two levels below the workspace root")
        .to_path_buf()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Every `Cargo.toml` of the workspace, skipping build output, vendored trees
/// and `.codex`, where local tools keep copies of other source revisions.
/// Links are not followed: they lead out of the workspace, back into it or to
/// nothing.
fn manifests(root: &Path) -> Vec<PathBuf> {
    const SKIPPED: [&str; 9] = [
        "target",
        "dist",
        "vendor",
        "node_modules",
        ".codex",
        ".git",
        ".gradle",
        "build",
        ".build",
    ];
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    while let Some((directory, depth)) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                if depth < 5 && !SKIPPED.contains(&name.as_ref()) {
                    pending.push((path, depth + 1));
                }
            } else if kind.is_file() && name == "Cargo.toml" {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn manifest_inventory_covers_every_workspace_member() {
    let root = workspace_root();
    let found = manifests(&root);
    let workspace = read(&root.join("Cargo.toml"));
    let members = workspace
        .split_once("\nmembers = [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .expect("workspace members")
        .0;
    let mut checked = 0;
    for member in members.split('"').skip(1).step_by(2) {
        // Vendored trees are third-party source and stay outside the scan.
        if member.starts_with("vendor/") {
            continue;
        }
        let directories = member.strip_suffix("/*").map_or_else(
            || vec![root.join(member)],
            |parent| {
                fs::read_dir(root.join(parent))
                    .expect("member directory")
                    .map(|entry| entry.expect("member entry").path())
                    .filter(|path| path.join("Cargo.toml").is_file())
                    .collect()
            },
        );
        for directory in directories {
            let manifest = directory.join("Cargo.toml");
            assert!(
                found.contains(&manifest),
                "{} is not scanned",
                manifest.display()
            );
            checked += 1;
        }
    }
    assert!(checked > 100, "workspace members were not read: {checked}");
    assert!(
        found
            .iter()
            .all(|path| !path.starts_with(root.join(".codex"))),
        "a local tool's source copy is not part of the workspace"
    );
}

#[cfg(unix)]
#[test]
fn manifest_inventory_does_not_follow_links() {
    let root = std::env::temp_dir().join(format!("iroha-fhe-manifests-{}", std::process::id()));
    fs::create_dir_all(root.join("member")).expect("member directory");
    fs::create_dir_all(root.join("links")).expect("link directory");
    fs::write(root.join("member/Cargo.toml"), "[package]\n").expect("member manifest");
    std::os::unix::fs::symlink(root.join("missing"), root.join("links/Cargo.toml"))
        .expect("dangling link");
    std::os::unix::fs::symlink(root.join("member"), root.join("links/member"))
        .expect("directory link");
    let found = manifests(&root);
    fs::remove_dir_all(&root).expect("remove the test directory");
    assert_eq!(found, [root.join("member/Cargo.toml")]);
}

/// The body of one TOML table of a manifest, up to the next table header.
fn table<'a>(manifest: &'a str, header: &str) -> &'a str {
    let mut start = None;
    let mut offset = 0;
    for line in manifest.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some(begin) = start {
            if trimmed.starts_with('[') {
                return &manifest[begin..offset];
            }
        } else if trimmed == header {
            start = Some(offset + line.len());
        }
        offset += line.len();
    }
    start.map_or("", |begin| &manifest[begin..])
}

#[test]
fn dependency_tables_accept_crlf_and_stop_at_the_next_header() {
    let manifest = "[dev-dependencies]\r\nfirst = {}\r\n  [dependencies]\r\nsecond = {}\r\n";
    assert_eq!(table(manifest, "[dev-dependencies]").trim(), "first = {}");
    assert_eq!(table(manifest, "[dependencies]").trim(), "second = {}");
    assert!(table(manifest, "[features]").is_empty());
}

fn bgv_sources() -> Vec<(String, String)> {
    let directory = crate_root().join("src/bgv");
    let mut pending = vec![directory.clone()];
    let mut sources = Vec::new();
    while let Some(parent) = pending.pop() {
        for entry in fs::read_dir(&parent).expect("BGV source directory") {
            let entry = entry.expect("BGV source entry");
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                sources.push((
                    path.strip_prefix(&directory)
                        .expect("BGV source descendant")
                        .to_string_lossy()
                        .replace('\\', "/"),
                    read(&path),
                ));
            }
        }
    }
    sources.sort();
    assert!(sources.len() >= 12, "src/bgv lost files: {}", sources.len());
    sources
}

#[test]
fn source_inventory_checks_nested_production_modules() {
    let sources = bgv_sources();
    let opening = &sources
        .iter()
        .find(|(name, _)| name == "threshold/opening.rs")
        .expect("local opening must receive every production-surface check")
        .1;
    assert!(production_part(opening).contains("pub fn open_local("));
    assert!(!production_part(opening).contains("FixtureEntropy"));
}

/// The part of a source file before its inline test module.
fn production_part(source: &str) -> &str {
    source
        .find("\n#[cfg(test)]\nmod tests")
        .or_else(|| source.find("\n#[cfg(test)]\npub(super) mod tests"))
        .map_or(source, |end| &source[..end])
}

/// Taplo can wrap the feature array and add a trailing comma. Keep the exact
/// path, default-feature policy and feature list when matching the declaration.
fn has_crypto_fixture_edge(manifest: &str) -> bool {
    let mut lines = table(manifest, "[dev-dependencies]").lines().map(str::trim);
    let Some(first) = lines.find(|line| line.starts_with("iroha_fhe = ")) else {
        return false;
    };
    let mut declaration = first.to_owned();
    while !declaration.ends_with('}') {
        let Some(next) = lines.next() else {
            return false;
        };
        declaration.push_str(next);
    }
    declaration.replace(",]", "]")
        == r#"iroha_fhe = { path = "../iroha_fhe", default-features = false, features = ["bgv-test-fixtures"] }"#
}

#[test]
fn crypto_fixture_edge_requires_the_exact_test_dependency() {
    let manifest = r#"
[dev-dependencies]
iroha_fhe = { path = "../iroha_fhe", default-features = false, features = ["bgv-test-fixtures"] }
"#;
    assert!(has_crypto_fixture_edge(manifest));
    assert!(has_crypto_fixture_edge(&manifest.replace('\n', "\r\n")));
    assert!(has_crypto_fixture_edge(&manifest.replace(
        r#"["bgv-test-fixtures"]"#,
        "[\n  \"bgv-test-fixtures\",\n]",
    )));
    for (from, to) in [
        ("dev-dependencies", "dependencies"),
        ("iroha_fhe =", "# iroha_fhe ="),
        ("../iroha_fhe", "../other"),
        ("false", "true"),
        (FIXTURE_FEATURE, "simd"),
        (FIXTURE_FEATURE, r#"bgv-test-fixtures", "simd"#),
    ] {
        assert!(!has_crypto_fixture_edge(&manifest.replace(from, to)));
    }
}

#[test]
fn only_explicit_test_owners_enable_the_fixture_feature() {
    let root = workspace_root();
    let own = crate_root().join("Cargo.toml");
    let all = manifests(&root);
    assert!(
        all.len() > 50,
        "the workspace walk found only {} manifests",
        all.len()
    );
    assert!(all.contains(&own));
    for manifest in &all {
        let text = read(manifest);
        if manifest == &own {
            // Declared as a feature and enabled from the dev-dependencies, nowhere else.
            assert!(table(&text, "[features]").contains(&format!("{FIXTURE_FEATURE} = []")));
            assert!(table(&text, "[dev-dependencies]").contains(FIXTURE_FEATURE));
            assert!(!table(&text, "[dependencies]").contains(FIXTURE_FEATURE));
            let default_line = table(&text, "[features]")
                .lines()
                .find(|line| line.starts_with("default ="))
                .expect("default features");
            assert!(!default_line.contains(FIXTURE_FEATURE));
            // Once as the feature declaration and once in the dev-dependency.
            assert_eq!(
                text.matches(FIXTURE_FEATURE).count(),
                2,
                "{}",
                manifest.display()
            );
        } else if manifest == &root.join("crates/iroha_crypto/Cargo.toml") {
            // The higher-level RAM-LFE composition has exactly one test-only edge.
            assert!(has_crypto_fixture_edge(&text), "{}", manifest.display());
            assert_eq!(text.matches(FIXTURE_FEATURE).count(), 1);
            assert!(!table(&text, "[dependencies]").contains(FIXTURE_FEATURE));
            assert!(!table(&text, "[features]").contains(FIXTURE_FEATURE));
        } else {
            assert!(
                !text.contains(FIXTURE_FEATURE),
                "{} names the test-only feature",
                manifest.display()
            );
        }
    }
}

#[test]
fn production_dependencies_are_the_documented_four() {
    let text = read(&crate_root().join("Cargo.toml"));
    let mut names: Vec<&str> = table(&text, "[dependencies]")
        .lines()
        .filter(|line| !line.trim_start().starts_with('#') && line.contains('='))
        .filter_map(|line| line.split('=').next())
        .map(str::trim)
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["blake3", "getrandom", "thiserror", "zeroize"]);
    // No target-specific or build dependency table adds another production edge.
    assert!(!text.contains("[target."));
    assert!(!text.contains("[build-dependencies]"));
}

#[test]
fn seeded_and_explicit_coin_entry_points_are_not_public_outside_the_fixtures() {
    let sources = bgv_sources();
    let module = &sources
        .iter()
        .find(|(name, _)| name == "mod.rs")
        .expect("mod.rs")
        .1;
    // The fixture module is compiled only for tests or with the fixture feature.
    assert!(
        module.contains("#[cfg(any(test, feature = \"bgv-test-fixtures\"))]\npub mod fixtures;")
    );
    assert_eq!(module.matches("mod fixtures;").count(), 1);
    for (name, source) in &sources {
        let production = production_part(source);
        if name == "fixtures.rs" {
            continue;
        }
        for line in production.lines() {
            let trimmed = line.trim_start();
            let Some(rest) = trimmed
                .strip_prefix("pub fn ")
                .or_else(|| trimmed.strip_prefix("pub const fn "))
            else {
                continue;
            };
            let function = rest.split(['(', '<']).next().unwrap_or("");
            // Entry points that take an entropy source, a seed or coins stay inside the module.
            for suffix in ["_with", "_from_coins", "from_coins", "from_coefficients"] {
                assert!(
                    !function.ends_with(suffix),
                    "{name}: `{function}` takes caller-chosen coins and must not be public"
                );
            }
            if name == "fault.rs" {
                // `arm` and `disarm` are public only under the fixture configuration.
                assert!(matches!(function, "arm" | "disarm"), "{name}: {function}");
            }
        }
        // No production signature mentions a seed or the fixture entropy.
        assert!(
            !production.contains("FixtureEntropy"),
            "{name} names the fixture entropy"
        );
    }
    let fault = &sources
        .iter()
        .find(|(name, _)| name == "fault.rs")
        .expect("fault.rs")
        .1;
    for function in ["pub fn arm(", "pub fn disarm("] {
        let position = fault.find(function).expect("fault hook");
        assert!(
            fault[..position].ends_with("#[cfg(any(test, feature = \"bgv-test-fixtures\"))]\n"),
            "{function} is not gated"
        );
    }
    // The only entropy the public generators use is the operating system's.
    let coins = &sources
        .iter()
        .find(|(name, _)| name == "coins.rs")
        .expect("coins.rs")
        .1;
    assert!(production_part(coins).contains("getrandom::fill(seed)"));
    assert!(production_part(coins).contains("pub(super) trait EntropySource"));
}

#[test]
fn the_production_path_uses_no_floating_point_and_no_u128_reconstruction() {
    let mut sources = bgv_sources();
    for name in ["natural.rs", "ntt_plan.rs", "rns_chain.rs"] {
        sources.push((name.to_owned(), read(&crate_root().join("src").join(name))));
    }
    for (name, source) in &sources {
        let production = production_part(source);
        for forbidden in ["f32", "f64", ".powf(", ".sqrt(", ".ln(", ".log2("] {
            assert!(
                !production
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("//"))
                    .any(|line| line.contains(forbidden)),
                "{name}: floating point `{forbidden}` in production code"
            );
        }
        // The retained 128-bit reconstruction helpers are not used by the new path.
        for retained in [
            "rns::reconstruct",
            "reconstruct_coefficient",
            "reconstruct_polynomial",
            "basis_extend_target_limbs",
            "checked_modulus_product",
            "garner_reconstruct_u128",
        ] {
            assert!(
                !production.contains(retained),
                "{name}: `{retained}` reconstructs through u128"
            );
        }
    }
}

#[test]
fn offline_threshold_custody_exposes_only_the_declared_public_owners() {
    let source = read(&crate_root().join("src/bgv/threshold.rs"));
    let production = production_part(&source);
    // Review additions to the deliberately small public surface explicitly.
    let mut functions: Vec<_> = production
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .strip_prefix("pub fn ")
                .or_else(|| line.trim_start().strip_prefix("pub const fn "))
                .map(|rest| rest.split(['(', '<']).next().expect("function name"))
        })
        .collect();
    functions.sort_unstable();
    let mut expected = vec![
        "new",
        "identity",
        "key_context",
        "epoch",
        "threshold",
        "participants",
        "validate_selection_metadata",
        "context",
        "instance",
        "participant",
        "secret_buffer_bytes",
        "required_secret_bytes",
        "split",
        "context",
        "instance",
        "remaining",
        "take_share",
        "new",
        "context",
        "instance",
        "participants",
        "identity",
        "reason",
        "into_parts",
        "context",
        "instance",
        "participant",
        "selection_identity",
        "secret_buffer_bytes",
        "try_into_subset_additive",
    ];
    expected.sort_unstable();
    assert_eq!(functions, expected);
    assert!(production.contains("key: SecretKey"));
    assert!(production.contains("words: RnsPoly"));
    assert!(production.contains("material: Option<DealerMaterial>"));
    assert!(!production.contains("impl Clone for SecretKeyShare"));
    assert!(!production.contains("impl Clone for DealerKeyShares"));
    assert!(!production.contains("impl Clone for SubsetSecretKeyShare"));
    assert!(!production.contains("impl Clone for ThresholdShareConversionError"));
    assert!(production.contains("share: SecretKeyShare"));
    assert!(production.contains("participants: &'a [u16]"));
    assert!(production.contains("words: self.words"));
    assert!(production.contains("self.reason, self.share"));
    assert!(!production.contains("#[derive(Clone)]"));
    assert!(production.contains(
        "#[cfg(any(test, feature = \"bgv-test-fixtures\"))]\n    pub(super) fn words_for_fixture"
    ));
    assert!(production.contains("&mut OsEntropy"));
    assert!(production.contains("fixed.multiply("));
    assert!(!production.contains("c1"));
    let fixtures = read(&crate_root().join("src/bgv/fixtures.rs"));
    assert!(fixtures.contains("pub fn threshold_share_words"));
    assert!(fixtures.contains("pub fn threshold_dealer"));
    assert!(fixtures.contains("pub fn threshold_subset_share_words"));
    assert!(fixtures.contains("pub fn threshold_share_buffer_address"));
    assert!(fixtures.contains("pub fn threshold_subset_share_buffer_address"));
}

#[test]
fn local_threshold_opening_exposes_no_partial_decryption_or_share_export() {
    let source = read(&crate_root().join("src/bgv/threshold/opening.rs"));
    let production = production_part(&source);
    let mut functions: Vec<_> = production
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .strip_prefix("pub fn ")
                .or_else(|| line.trim_start().strip_prefix("pub const fn "))
                .map(|rest| rest.split(['(', '<']).next().expect("function name"))
        })
        .collect();
    functions.sort_unstable();
    assert_eq!(
        functions,
        [
            "into_parts",
            "open_local",
            "reason",
            "required_opening_secret_bytes"
        ]
    );
    assert!(production.contains("shares: Vec<SubsetSecretKeyShare>"));
    assert!(!production.contains("impl Clone for ThresholdOpeningError"));
    assert!(!production.contains("#[derive(Clone)]"));
}
