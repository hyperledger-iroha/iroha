#![deny(warnings)]
//! Shared build utilities for the Iroha workspace.
use std::{
    env, fs,
    path::{Component, Path, PathBuf},
};
#[cfg(all(feature = "dev-tools", feature = "norito-json"))]
pub mod report;

const VERGEN_GIT_SHA_ENV: &str = "VERGEN_GIT_SHA";
const VERGEN_CARGO_FEATURES_ENV: &str = "VERGEN_CARGO_FEATURES";
const VERGEN_CARGO_TARGET_TRIPLE_ENV: &str = "VERGEN_CARGO_TARGET_TRIPLE";
const IROHA_DPN_VALIDATOR_RELEASE_COMMIT_ENV: &str = "IROHA_DPN_VALIDATOR_RELEASE_COMMIT";
#[cfg(test)]
const LOCAL_FAST_BUILD_GIT_SHA: &str = "local-fast-build";
const GIT_RERUN_ENV_VARS: &[&str] = &[VERGEN_GIT_SHA_ENV, IROHA_DPN_VALIDATOR_RELEASE_COMMIT_ENV];
#[derive(Debug)]
struct GitDirectories {
    worktree: PathBuf,
    common: PathBuf,
}
/// Emit git and cargo-related metadata expected by workspace crates.
pub fn emit_git_info() {
    emit_cargo_target_triple();
    emit_cargo_features();
    emit_git_sha();
    emit_git_rerun_hints();
}
fn emit_cargo_target_triple() {
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    println!("cargo:rustc-env={VERGEN_CARGO_TARGET_TRIPLE_ENV}={target}");
}
fn emit_cargo_features() {
    let parsed_features = env::var("CARGO_CFG_FEATURE")
        .ok()
        .as_deref()
        .map(parse_cfg_features)
        .unwrap_or_default();
    let feature_list = if parsed_features.is_empty() {
        "unknown".to_owned()
    } else {
        parsed_features.join(",")
    };
    println!("cargo:rustc-env={VERGEN_CARGO_FEATURES_ENV}={feature_list}");
}
fn emit_git_sha() {
    let sha = git_commit_hash().unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env={VERGEN_GIT_SHA_ENV}={sha}");
}
fn git_commit_hash() -> Option<String> {
    if let Some(sha) = env_git_commit_hash() {
        return Some(sha);
    }
    let git_dirs = resolve_git_directories()?;
    read_head_commit_hash(&git_dirs)
}
fn env_git_commit_hash() -> Option<String> {
    let sha = match env::var(VERGEN_GIT_SHA_ENV) {
        Ok(sha) => sha,
        Err(env::VarError::NotPresent) => return None,
        Err(env::VarError::NotUnicode(_)) => panic!("VERGEN_GIT_SHA must be valid UTF-8"),
    };
    // Validate before emitting Cargo directives: padding or a newline must never
    // be normalized into a different identity or inject another directive.
    assert!(
        valid_compiled_source_override(&sha),
        "VERGEN_GIT_SHA must be an exact lowercase 40-digit commit or local-fast-build"
    );
    Some(sha)
}
fn valid_compiled_source_override(sha: &str) -> bool {
    sha == "local-fast-build"
        || (sha.len() == 40
            && sha
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
}
fn emit_git_rerun_hints() {
    for env_var in GIT_RERUN_ENV_VARS {
        println!("cargo:rerun-if-env-changed={env_var}");
    }
    let git_sha_override = env::var(VERGEN_GIT_SHA_ENV).ok();
    if !should_emit_git_filesystem_rerun_hints(git_sha_override.as_deref()) {
        return;
    }
    let Some(git_dirs) = resolve_git_directories() else {
        return;
    };
    for path in git_filesystem_rerun_paths(&git_dirs) {
        emit_existing_rerun_if_changed(&path);
    }
}
fn git_filesystem_rerun_paths(git_dirs: &GitDirectories) -> Vec<PathBuf> {
    let head_path = git_dirs.worktree.join("HEAD");
    let mut paths = vec![head_path.clone()];
    let Some(head_ref) = read_head_reference(&head_path) else {
        // A detached HEAD does not consume loose or packed references.
        return paths;
    };
    let Some(head_ref) = head_ref.to_str() else {
        return paths;
    };
    paths.push(git_dirs.worktree.join("commondir"));
    let reference_root = if reference_is_worktree_local(head_ref) {
        &git_dirs.worktree
    } else {
        &git_dirs.common
    };
    if let Some(path) = reference_watch_path(reference_root, head_ref) {
        // If packed/unborn, watch the nearest existing loose parent too: a later
        // loose ref takes precedence. Deleting a watched loose ref also reruns us.
        paths.push(path);
    }
    let loose_hash = [&git_dirs.worktree, &git_dirs.common]
        .into_iter()
        .find_map(|directory| read_loose_reference_hash(directory, head_ref));
    if loose_hash.is_none() {
        // Unrelated ref packing cannot change an already resolved loose HEAD.
        // Missing packed-refs requires watching its parent so first creation is seen.
        let packed = git_dirs.common.join("packed-refs");
        paths.push(if packed.exists() {
            packed
        } else {
            git_dirs.common.clone()
        });
    }
    paths.retain(|path| path.exists());
    paths.sort();
    paths.dedup();
    paths
}
fn should_emit_git_filesystem_rerun_hints(git_sha_override: Option<&str>) -> bool {
    git_sha_override.is_none()
}
fn resolve_git_directories() -> Option<GitDirectories> {
    let worktree = resolve_git_dir()?;
    let common = resolve_common_git_dir(&worktree);
    Some(GitDirectories { worktree, common })
}
fn resolve_git_dir() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);
    let (workspace_root, git_entry) = find_git_entry(manifest_dir)?;
    if git_entry.is_dir() {
        return Some(git_entry);
    }
    let contents = fs::read_to_string(git_entry).ok()?;
    let git_dir = PathBuf::from(parse_gitdir_declaration(&contents)?);
    if git_dir.is_absolute() {
        Some(git_dir)
    } else {
        Some(workspace_root.join(git_dir))
    }
}
fn find_git_entry(mut current_dir: PathBuf) -> Option<(PathBuf, PathBuf)> {
    loop {
        let git_entry = current_dir.join(".git");
        if git_entry.is_dir() || git_entry.is_file() {
            return Some((current_dir, git_entry));
        }
        if !current_dir.pop() {
            return None;
        }
    }
}
fn parse_gitdir_declaration(contents: &str) -> Option<&str> {
    let path = contents.trim().strip_prefix("gitdir:")?.trim();
    if path.is_empty() { None } else { Some(path) }
}
fn resolve_common_git_dir(git_dir: &Path) -> PathBuf {
    let Some(path) = fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .and_then(|contents| parse_commondir_declaration(&contents).map(PathBuf::from))
    else {
        return git_dir.to_path_buf();
    };
    let common = if path.is_absolute() {
        path
    } else {
        git_dir.join(path)
    };
    fs::canonicalize(&common).unwrap_or(common)
}
fn parse_commondir_declaration(contents: &str) -> Option<&str> {
    let path = contents.trim();
    if path.is_empty() { None } else { Some(path) }
}
fn read_head_commit_hash(git_dirs: &GitDirectories) -> Option<String> {
    let head_contents = fs::read_to_string(git_dirs.worktree.join("HEAD")).ok()?;
    parse_head_reference(&head_contents).map_or_else(
        || parse_commit_hash(&head_contents).map(ToOwned::to_owned),
        |reference| read_reference_hash(git_dirs, reference),
    )
}
fn read_reference_hash(git_dirs: &GitDirectories, reference: &str) -> Option<String> {
    safe_reference_path(&git_dirs.worktree, reference)?;
    for git_dir in [&git_dirs.worktree, &git_dirs.common] {
        if let Some(hash) = read_loose_reference_hash(git_dir, reference) {
            return Some(hash);
        }
    }
    read_packed_reference_hash(&git_dirs.common, reference)
}
fn read_loose_reference_hash(git_dir: &Path, reference: &str) -> Option<String> {
    let path = safe_reference_path(git_dir, reference)?;
    let contents = fs::read_to_string(path).ok()?;
    parse_commit_hash(&contents).map(ToOwned::to_owned)
}
fn safe_reference_path(git_dir: &Path, reference: &str) -> Option<PathBuf> {
    let reference = Path::new(reference);
    if reference.is_absolute()
        || !reference
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return None;
    }
    Some(git_dir.join(reference))
}
fn reference_is_worktree_local(reference: &str) -> bool {
    ["refs/bisect/", "refs/worktree/", "refs/rewritten/"]
        .iter()
        .any(|prefix| reference.starts_with(prefix))
}
fn reference_watch_path(git_dir: &Path, reference: &str) -> Option<PathBuf> {
    let mut candidate = safe_reference_path(git_dir, reference)?;
    let refs_root = git_dir.join("refs");
    let boundary = if candidate.starts_with(&refs_root) {
        refs_root
    } else {
        git_dir.to_path_buf()
    };
    loop {
        if candidate.exists() {
            return Some(candidate);
        }
        if candidate == boundary || !candidate.pop() {
            break;
        }
    }
    boundary
        .exists()
        .then_some(boundary)
        .or_else(|| git_dir.exists().then(|| git_dir.to_path_buf()))
}
fn read_packed_reference_hash(git_dir: &Path, reference: &str) -> Option<String> {
    let packed_refs_contents = fs::read_to_string(git_dir.join("packed-refs")).ok()?;
    parse_packed_ref_hash(&packed_refs_contents, reference).map(ToOwned::to_owned)
}
fn read_head_reference(head_path: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string(head_path).ok()?;
    parse_head_reference(&contents).map(PathBuf::from)
}
fn parse_head_reference(contents: &str) -> Option<&str> {
    let trimmed = contents.trim();
    let reference = trimmed.strip_prefix("ref: ")?;
    if reference.is_empty() {
        None
    } else {
        Some(reference)
    }
}
fn parse_commit_hash(contents: &str) -> Option<&str> {
    let trimmed = contents.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        None
    } else {
        Some(trimmed)
    }
}
fn parse_packed_ref_hash<'a>(contents: &'a str, reference: &str) -> Option<&'a str> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let packed_ref = parts.next()?;
        if parts.next().is_none() && packed_ref == reference && parse_commit_hash(hash).is_some() {
            return Some(hash);
        }
    }
    None
}
fn parse_cfg_features(contents: &str) -> Vec<String> {
    let mut features: Vec<String> = contents
        .split(',')
        .map(str::trim)
        .filter(|feature| !feature.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    features.sort_unstable();
    features.dedup();
    features
}
fn emit_existing_rerun_if_changed(path: &Path) {
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emit_git_info_runs() {
        emit_git_info();
    }
    #[test]
    fn git_rerun_env_vars_tracks_git_sha_override() {
        assert_eq!(
            GIT_RERUN_ENV_VARS,
            &[VERGEN_GIT_SHA_ENV, IROHA_DPN_VALIDATOR_RELEASE_COMMIT_ENV,]
        );
    }
    #[test]
    fn local_fast_git_sha_skips_git_filesystem_rerun_hints() {
        assert!(!should_emit_git_filesystem_rerun_hints(Some(
            LOCAL_FAST_BUILD_GIT_SHA
        )));
    }
    #[test]
    fn compiled_source_override_rejects_normalization_and_directive_injection() {
        for source in [
            "",
            "unknown",
            " 1111111111111111111111111111111111111111",
            "1111111111111111111111111111111111111111\n",
            "1111111111111111111111111111111111111111\ncargo:rustc-env=VERGEN_GIT_SHA=local-fast-build",
            "ABCDEF1111111111111111111111111111111111",
            "local-fast-build ",
        ] {
            assert!(!valid_compiled_source_override(source));
        }
        assert!(valid_compiled_source_override(
            "1111111111111111111111111111111111111111"
        ));
        assert!(valid_compiled_source_override("local-fast-build"));
    }

    #[test]
    fn exact_git_sha_skips_git_filesystem_rerun_hints() {
        assert!(!should_emit_git_filesystem_rerun_hints(Some(
            "6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00"
        )));
    }
    #[test]
    fn only_missing_git_sha_uses_git_filesystem_rerun_hints() {
        assert!(should_emit_git_filesystem_rerun_hints(None));
        for git_sha_override in [Some(""), Some(" \n"), Some("unknown")] {
            assert!(!should_emit_git_filesystem_rerun_hints(git_sha_override));
        }
    }
    #[test]
    fn parse_head_reference_parses_symbolic_head() {
        assert_eq!(
            parse_head_reference("ref: refs/heads/main\n"),
            Some("refs/heads/main")
        );
    }
    #[test]
    fn parse_head_reference_ignores_detached_head() {
        assert_eq!(
            parse_head_reference("6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00\n"),
            None
        );
    }
    #[test]
    fn parse_head_reference_rejects_empty_ref() {
        assert_eq!(parse_head_reference("ref: \n"), None);
    }
    #[test]
    fn parse_gitdir_declaration_parses_path() {
        assert_eq!(
            parse_gitdir_declaration("gitdir: /tmp/worktree/.git\n"),
            Some("/tmp/worktree/.git")
        );
    }
    #[test]
    fn parse_gitdir_declaration_rejects_empty_path() {
        assert_eq!(parse_gitdir_declaration("gitdir:\n"), None);
    }
    #[test]
    fn parse_commondir_declaration_parses_linked_worktree_path() {
        assert_eq!(parse_commondir_declaration("../..\n"), Some("../.."));
    }
    #[test]
    fn parse_commondir_declaration_rejects_empty_path() {
        assert_eq!(parse_commondir_declaration(" \n"), None);
    }
    #[test]
    fn linked_worktree_reads_head_from_common_packed_refs() {
        const SHA: &str = "6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00";
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time follows the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "iroha-build-support-{}-{unique}",
            std::process::id()
        ));
        let common = root.join("repo.git");
        let worktree = common.join("worktrees").join("linked");
        fs::create_dir_all(&worktree).expect("create linked-worktree metadata fixture");
        fs::create_dir_all(common.join("refs").join("heads"))
            .expect("create common loose-ref parent");
        fs::write(worktree.join("commondir"), "../..\n").expect("write linked-worktree commondir");
        fs::write(worktree.join("HEAD"), "ref: refs/heads/optimizations\n")
            .expect("write linked-worktree HEAD");
        fs::write(
            common.join("packed-refs"),
            format!("{SHA} refs/heads/optimizations\n"),
        )
        .expect("write common packed refs");
        let resolved_common = resolve_common_git_dir(&worktree);
        assert_eq!(
            resolved_common,
            fs::canonicalize(&common).expect("canonical common git directory")
        );
        let git_dirs = GitDirectories {
            worktree,
            common: resolved_common.clone(),
        };
        assert_eq!(read_head_commit_hash(&git_dirs).as_deref(), Some(SHA));
        assert_eq!(
            reference_watch_path(&resolved_common, "refs/heads/optimizations"),
            Some(resolved_common.join("refs").join("heads"))
        );
        fs::remove_dir_all(root).expect("remove linked-worktree metadata fixture");
    }
    #[test]
    fn unborn_branch_watches_existing_loose_ref_parent() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time follows the Unix epoch")
            .as_nanos();
        let git_dir = std::env::temp_dir().join(format!(
            "iroha-build-support-unborn-{}-{unique}",
            std::process::id()
        ));
        let heads = git_dir.join("refs").join("heads");
        fs::create_dir_all(&heads).expect("create unborn branch ref parent");
        assert_eq!(
            reference_watch_path(&git_dir, "refs/heads/main"),
            Some(heads.clone())
        );
        fs::write(
            heads.join("main"),
            "1111111111111111111111111111111111111111\n",
        )
        .expect("publish first loose branch ref");
        assert_eq!(
            reference_watch_path(&git_dir, "refs/heads/main"),
            Some(heads.join("main"))
        );
        fs::remove_dir_all(git_dir).expect("remove unborn branch fixture");
    }
    #[test]
    fn worktree_local_reference_namespaces_are_classified_exactly() {
        assert!(reference_is_worktree_local("refs/bisect/good"));
        assert!(reference_is_worktree_local("refs/worktree/private"));
        assert!(reference_is_worktree_local("refs/rewritten/topic"));
        assert!(!reference_is_worktree_local("refs/heads/optimizations"));
    }
    // The wall clock can repeat across concurrent tests, especially on macOS.
    static NEXT_GIT_WATCH_FIXTURE: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    struct GitWatchFixture {
        root: PathBuf,
        dirs: GitDirectories,
    }
    impl GitWatchFixture {
        fn new(linked: bool) -> Self {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self::new_at(linked, nonce)
        }
        fn new_at(linked: bool, nonce: u128) -> Self {
            let root = loop {
                let sequence =
                    NEXT_GIT_WATCH_FIXTURE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let root = std::env::temp_dir().join(format!(
                    "iroha-git-watch-{}-{nonce}-{sequence}",
                    std::process::id()
                ));
                // Claim a fresh owner before creating children; never reuse another fixture.
                match fs::create_dir(&root) {
                    Ok(()) => break root,
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(error) => panic!("create owned Git metadata fixture: {error}"),
                }
            };
            let common = root.join("repo.git");
            let worktree = if linked {
                common.join("worktrees/linked")
            } else {
                common.clone()
            };
            fs::create_dir_all(&worktree).unwrap();
            fs::create_dir_all(common.join("refs/heads")).unwrap();
            fs::write(worktree.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            if linked {
                fs::write(worktree.join("commondir"), "../..\n").unwrap();
            }
            Self {
                root,
                dirs: GitDirectories { worktree, common },
            }
        }
        fn loose(&self, hash: &str) {
            fs::write(
                self.dirs.common.join("refs/heads/main"),
                format!("{hash}\n"),
            )
            .unwrap();
        }
        fn packed(&self, hash: &str) {
            fs::write(
                self.dirs.common.join("packed-refs"),
                format!("{hash} refs/heads/main\n"),
            )
            .unwrap();
        }
        fn watches(&self, path: &Path) -> bool {
            git_filesystem_rerun_paths(&self.dirs)
                .iter()
                .any(|watched| watched == path)
        }
    }
    impl Drop for GitWatchFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    const WATCH_SHA_A: &str = "1111111111111111111111111111111111111111";
    const WATCH_SHA_B: &str = "2222222222222222222222222222222222222222";
    #[test]
    fn git_watch_fixtures_with_identical_clock_have_independent_roots_and_cleanup() {
        let first = GitWatchFixture::new_at(true, 0);
        let second = GitWatchFixture::new_at(true, 0);
        assert_ne!(first.root, second.root);
        first.loose(WATCH_SHA_A);
        second.loose(WATCH_SHA_B);
        assert_eq!(
            read_head_commit_hash(&first.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
        assert_eq!(
            read_head_commit_hash(&second.dirs).as_deref(),
            Some(WATCH_SHA_B)
        );
        let second_root = second.root.clone();
        drop(first);
        assert!(second_root.is_dir());
        assert_eq!(
            read_head_commit_hash(&second.dirs).as_deref(),
            Some(WATCH_SHA_B)
        );
        drop(second);
        assert!(!second_root.exists());
    }
    #[test]
    fn loose_head_ignores_unrelated_packed_refs_but_tracks_commit_change() {
        let fixture = GitWatchFixture::new(false);
        fixture.loose(WATCH_SHA_A);
        fixture.packed(WATCH_SHA_B);
        let before = git_filesystem_rerun_paths(&fixture.dirs);
        assert!(fixture.watches(&fixture.dirs.common.join("refs/heads/main")));
        assert!(!fixture.watches(&fixture.dirs.common.join("packed-refs")));
        fixture.packed(WATCH_SHA_A);
        assert_eq!(git_filesystem_rerun_paths(&fixture.dirs), before);
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
        fixture.loose(WATCH_SHA_B);
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_B)
        );
    }
    #[test]
    fn packed_head_tracks_packed_file_and_future_loose_ref() {
        let fixture = GitWatchFixture::new(false);
        fixture.packed(WATCH_SHA_A);
        assert!(fixture.watches(&fixture.dirs.common.join("packed-refs")));
        assert!(fixture.watches(&fixture.dirs.common.join("refs/heads")));
        fixture.packed(WATCH_SHA_B);
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_B)
        );
        fixture.loose(WATCH_SHA_A);
        assert!(fixture.watches(&fixture.dirs.common.join("refs/heads/main")));
        assert!(!fixture.watches(&fixture.dirs.common.join("packed-refs")));
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
    }
    #[test]
    fn packing_current_loose_ref_preserves_identity_and_switches_watch() {
        let fixture = GitWatchFixture::new(false);
        fixture.loose(WATCH_SHA_A);
        fixture.packed(WATCH_SHA_A);
        let old_watches = git_filesystem_rerun_paths(&fixture.dirs);
        let loose = fixture.dirs.common.join("refs/heads/main");
        fs::remove_file(&loose).unwrap();
        assert!(
            old_watches.contains(&loose),
            "deleting the watched input invalidates Cargo"
        );
        assert!(fixture.watches(&fixture.dirs.common.join("packed-refs")));
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
    }
    #[test]
    fn detached_head_watches_only_head_and_retains_exact_identity() {
        let fixture = GitWatchFixture::new(true);
        let head = fixture.dirs.worktree.join("HEAD");
        fs::write(&head, WATCH_SHA_A).unwrap();
        fixture.packed(WATCH_SHA_B);
        assert_eq!(
            git_filesystem_rerun_paths(&fixture.dirs),
            vec![head.clone()]
        );
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
        fs::write(&head, WATCH_SHA_B).unwrap();
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_B)
        );
    }
    #[test]
    fn linked_worktree_watches_shared_loose_ref_and_own_head_and_commondir() {
        let fixture = GitWatchFixture::new(true);
        fixture.loose(WATCH_SHA_A);
        fixture.packed(WATCH_SHA_B);
        assert_eq!(
            git_filesystem_rerun_paths(&fixture.dirs),
            vec![
                fixture.dirs.common.join("refs/heads/main"),
                fixture.dirs.worktree.join("HEAD"),
                fixture.dirs.worktree.join("commondir"),
            ]
        );
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
    }
    #[test]
    fn worktree_local_head_watches_local_ref_instead_of_shared_branch_refs() {
        let fixture = GitWatchFixture::new(true);
        let local = fixture.dirs.worktree.join("refs/worktree/private");
        fs::create_dir_all(local.parent().unwrap()).unwrap();
        fs::write(&local, WATCH_SHA_A).unwrap();
        fs::write(
            fixture.dirs.worktree.join("HEAD"),
            "ref: refs/worktree/private\n",
        )
        .unwrap();
        assert!(fixture.watches(&local));
        assert!(!fixture.watches(&fixture.dirs.common.join("refs/heads")));
        assert!(!fixture.watches(&fixture.dirs.common.join("packed-refs")));
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
    }
    #[test]
    fn unborn_head_detects_first_packed_file_publication() {
        let fixture = GitWatchFixture::new(false);
        assert!(fixture.watches(&fixture.dirs.common));
        assert!(fixture.watches(&fixture.dirs.common.join("refs/heads")));
        assert_eq!(read_head_commit_hash(&fixture.dirs), None);
        fixture.packed(WATCH_SHA_A);
        assert!(fixture.watches(&fixture.dirs.common.join("packed-refs")));
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
    }
    #[test]
    fn malformed_loose_ref_keeps_consumed_packed_input_watched() {
        let fixture = GitWatchFixture::new(false);
        fixture.loose("invalid");
        fixture.packed(WATCH_SHA_A);
        assert!(fixture.watches(&fixture.dirs.common.join("refs/heads/main")));
        assert!(fixture.watches(&fixture.dirs.common.join("packed-refs")));
        assert_eq!(
            read_head_commit_hash(&fixture.dirs).as_deref(),
            Some(WATCH_SHA_A)
        );
    }
    #[test]
    fn git_reference_paths_reject_directory_escape() {
        let git_dir = Path::new("/repo.git");
        assert_eq!(
            safe_reference_path(git_dir, "refs/heads/main"),
            Some(git_dir.join("refs/heads/main"))
        );
        assert_eq!(safe_reference_path(git_dir, "../HEAD"), None);
        assert_eq!(safe_reference_path(git_dir, "/outside"), None);
    }
    #[test]
    fn parse_commit_hash_accepts_hex() {
        assert_eq!(
            parse_commit_hash("6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00\n"),
            Some("6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00")
        );
    }
    #[test]
    fn parse_commit_hash_rejects_non_hex() {
        assert_eq!(parse_commit_hash("not-a-hash\n"), None);
    }
    #[test]
    fn parse_packed_ref_hash_finds_matching_reference() {
        let packed_refs = "\
# pack-refs with: peeled fully-peeled sorted\n\
6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00 refs/heads/main\n\
";
        assert_eq!(
            parse_packed_ref_hash(packed_refs, "refs/heads/main"),
            Some("6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00")
        );
    }
    #[test]
    fn parse_packed_ref_hash_ignores_peeled_hash_lines() {
        let packed_refs = "\
6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00 refs/tags/v1\n\
^1111111111111111111111111111111111111111\n\
";
        assert_eq!(parse_packed_ref_hash(packed_refs, "refs/heads/main"), None);
    }
    #[test]
    fn parse_cfg_features_sorts_and_deduplicates() {
        assert_eq!(
            parse_cfg_features("telemetry,zk,telemetry,"),
            vec!["telemetry".to_owned(), "zk".to_owned()]
        );
    }
    #[test]
    fn parse_cfg_features_skips_empty_entries() {
        assert_eq!(parse_cfg_features(" , ,"), Vec::<String>::new());
    }
}
