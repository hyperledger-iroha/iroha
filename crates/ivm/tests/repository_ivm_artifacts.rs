//! Repository-wide ownership and freshness guard for checked-in IVM artifacts.

use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

const INVENTORY: &str = include_str!("../../../scripts/ivm_artifacts.tsv");
const EXPECTED_ARTIFACTS: usize = 59;

#[derive(Debug)]
struct Artifact<'a> {
    owner: &'a str,
    source_or_tag: &'a str,
    path: &'a str,
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("IVM crate belongs to the workspace")
        .to_path_buf()
}

fn safe_relative_path(raw: &str, extension: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    assert!(
        !path.is_absolute()
            && path.extension().is_some_and(|value| value == extension)
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "invalid repository artifact path {raw:?}"
    );
    path
}

fn inventory() -> Vec<Artifact<'static>> {
    let mut artifacts = Vec::new();
    let mut paths = BTreeSet::new();
    for (index, line) in INVENTORY.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            3,
            "invalid IVM artifact inventory row {}",
            index + 1
        );
        assert!(
            matches!(
                fields[0],
                "kotodama-standard" | "kotodama-zk" | "predecoder" | "default"
            ),
            "unknown artifact owner {:?} on row {}",
            fields[0],
            index + 1
        );
        let path = safe_relative_path(fields[2], "to");
        assert!(
            paths.insert(path),
            "duplicate artifact inventory path on row {}",
            index + 1
        );
        artifacts.push(Artifact {
            owner: fields[0],
            source_or_tag: fields[1],
            path: fields[2],
        });
    }
    assert_eq!(
        artifacts.len(),
        EXPECTED_ARTIFACTS,
        "the first-release inventory size is consensus-reviewed; update this assertion explicitly"
    );
    artifacts
}

fn repository_ivm_artifacts(root: &Path) -> BTreeSet<PathBuf> {
    let mut directories = vec![root.to_path_buf()];
    let mut artifacts = BTreeSet::new();
    while let Some(directory) = directories.pop() {
        let mut entries: Vec<_> = fs::read_dir(&directory)
            .unwrap_or_else(|error| {
                panic!("read artifact directory {}: {error}", directory.display())
            })
            .map(|entry| entry.expect("read artifact directory entry"))
            .collect();
        entries.sort_unstable_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("artifact traversal stays under the repository");
            let metadata = fs::symlink_metadata(&path).unwrap_or_else(|error| {
                panic!("inspect artifact path {}: {error}", path.display())
            });
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                if relative.components().count() == 1
                    && matches!(
                        relative.file_name().and_then(|name| name.to_str()),
                        Some(".git" | "dist" | "target")
                    )
                {
                    continue;
                }
                directories.push(path);
                continue;
            }
            if metadata.is_file() && path.extension().is_some_and(|value| value == "to") {
                let bytes = fs::read(&path)
                    .unwrap_or_else(|error| panic!("read artifact {}: {error}", path.display()));
                if bytes.starts_with(ivm::METADATA_MAGIC) {
                    assert!(
                        artifacts.insert(relative.to_path_buf()),
                        "duplicate repository artifact {}",
                        relative.display()
                    );
                }
            }
        }
    }
    artifacts
}

#[test]
fn every_checked_in_ivm_artifact_is_owned_authenticated_and_fresh() {
    let root = repository_root();
    let inventory = inventory();
    let declared: BTreeSet<_> = inventory
        .iter()
        .map(|artifact| safe_relative_path(artifact.path, "to"))
        .collect();
    assert_eq!(
        repository_ivm_artifacts(&root),
        declared,
        "repository IVM artifacts and scripts/ivm_artifacts.tsv must match exactly"
    );

    let expected_abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    let compiler = ivm::KotodamaCompiler::new();
    let zk_compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let predecoder = ivm::predecoder_fixtures::generated_predecoder_mixed_artifacts();

    for artifact in inventory {
        let relative = safe_relative_path(artifact.path, "to");
        let path = root.join(&relative);
        let bytes = fs::read(&path)
            .unwrap_or_else(|error| panic!("read owned artifact {}: {error}", path.display()));
        let parsed = ivm::ProgramMetadata::parse(&bytes)
            .unwrap_or_else(|error| panic!("{} has invalid metadata: {error}", path.display()));
        assert_eq!(
            parsed.header_len,
            ivm::HEADER_SIZE,
            "{} header",
            path.display()
        );
        assert_eq!(parsed.metadata.abi_version, 1, "{} ABI", path.display());
        assert_eq!(
            bytes.get(17..ivm::HEADER_SIZE),
            Some(expected_abi_hash.as_slice()),
            "{} does not authenticate the canonical ABI descriptor",
            path.display()
        );
        ivm::IVM::new(parsed.metadata.max_cycles.max(1))
            .load_program(&bytes)
            .unwrap_or_else(|error| panic!("{} does not load: {error}", path.display()));

        let rebuilt = match artifact.owner {
            "kotodama-standard" | "kotodama-zk" => {
                let source = safe_relative_path(artifact.source_or_tag, "ko");
                let source_path = root.join(&source);
                let source_text = fs::read_to_string(&source_path).unwrap_or_else(|error| {
                    panic!("read owned source {}: {error}", source_path.display())
                });
                let expected_zk = artifact.owner == "kotodama-zk";
                assert_eq!(
                    parsed.metadata.mode & 1 != 0,
                    expected_zk,
                    "{} has the wrong declared execution mode",
                    path.display()
                );
                let compiler = if expected_zk { &zk_compiler } else { &compiler };
                compiler
                    .compile_source(&source_text)
                    .unwrap_or_else(|error| {
                        panic!(
                            "compile {} for artifact parity: {error}",
                            source_path.display()
                        )
                    })
            }
            "predecoder" => {
                let tag: usize = artifact
                    .source_or_tag
                    .parse()
                    .expect("predecoder tag is usize");
                let (name, generated) = predecoder.get(tag).expect("known predecoder tag");
                assert_eq!(
                    relative.file_name().and_then(|value| value.to_str()),
                    Some(name.as_str()),
                    "predecoder inventory tag names the wrong file"
                );
                generated.clone()
            }
            "default" => {
                assert_eq!(artifact.source_or_tag, "v1");
                ivm::prebuilt_fixtures::build_default_executor_program()
            }
            _ => unreachable!("inventory parser rejects unknown owners"),
        };
        assert_eq!(
            bytes,
            rebuilt,
            "{} is stale relative to owner {} ({})",
            path.display(),
            artifact.owner,
            artifact.source_or_tag
        );
    }
}
