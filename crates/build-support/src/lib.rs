#![deny(warnings)]
//! Shared build utilities for the Iroha workspace.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Shared parsing and filesystem support for workspace report binaries.
#[cfg(feature = "norito-json")]
pub mod report {
    use std::{
        fmt,
        path::{Path, PathBuf},
    };

    use norito::json::{Map, Value};

    /// Error produced while loading or rendering a workspace report.
    #[derive(Debug)]
    pub enum ReportError {
        /// Filesystem input or output failed.
        Io(std::io::Error),
        /// Formatting into the report buffer failed.
        Fmt(fmt::Error),
        /// A JSON summary could not be decoded.
        Json {
            /// Path of the invalid summary.
            path: PathBuf,
            /// Decoder diagnostic.
            message: String,
        },
        /// A required JSON field was absent.
        MissingField {
            /// Path of the invalid summary.
            path: PathBuf,
            /// Missing field name.
            field: String,
        },
        /// A JSON field had the wrong type.
        InvalidType {
            /// Path of the invalid summary.
            path: PathBuf,
            /// Invalid field name.
            field: String,
            /// Required JSON type.
            expected: &'static str,
            /// Observed JSON type.
            actual: &'static str,
        },
        /// The artifact directory contained no summary inputs.
        EmptyDataset(PathBuf),
        /// Runs for one scenario disagreed on invariant metadata.
        Inconsistent {
            /// Scenario label.
            scenario: String,
            /// Description of the mismatch.
            detail: String,
        },
        /// Aggregating otherwise valid samples failed.
        Aggregate(String),
        /// Command-line or artifact-root input was invalid.
        Input(String),
    }

    impl fmt::Display for ReportError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Io(error) => write!(formatter, "I/O error: {error}"),
                Self::Fmt(error) => write!(formatter, "formatting error: {error}"),
                Self::Json { path, message } => write!(
                    formatter,
                    "failed to parse JSON summary {}: {message}",
                    path.display()
                ),
                Self::MissingField { path, field } => {
                    write!(
                        formatter,
                        "summary {} missing field `{field}`",
                        path.display()
                    )
                }
                Self::InvalidType {
                    path,
                    field,
                    expected,
                    actual,
                } => write!(
                    formatter,
                    "field `{field}` in {} expected {expected} but found {actual}",
                    path.display()
                ),
                Self::EmptyDataset(root) => write!(
                    formatter,
                    "no *.summary.json files found in {}",
                    root.display()
                ),
                Self::Inconsistent { scenario, detail } => write!(
                    formatter,
                    "scenario `{scenario}` has inconsistent data: {detail}"
                ),
                Self::Aggregate(detail) | Self::Input(detail) => formatter.write_str(detail),
            }
        }
    }

    impl std::error::Error for ReportError {}

    impl From<std::io::Error> for ReportError {
        fn from(error: std::io::Error) -> Self {
            Self::Io(error)
        }
    }

    impl From<fmt::Error> for ReportError {
        fn from(error: fmt::Error) -> Self {
            Self::Fmt(error)
        }
    }

    /// Result type shared by report binaries.
    pub type Result<T> = std::result::Result<T, ReportError>;

    /// Return sorted `*.summary.json` files from a validated artifact directory.
    pub fn summary_paths(root: &Path) -> Result<Vec<PathBuf>> {
        if !root.exists() {
            return Err(ReportError::Input(format!(
                "artifact directory {} does not exist",
                root.display()
            )));
        }
        if !root.is_dir() {
            return Err(ReportError::Input(format!(
                "artifact path {} is not a directory",
                root.display()
            )));
        }

        let mut paths = Vec::new();
        for entry in root.read_dir()? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".summary.json"))
            {
                paths.push(path);
            }
        }
        paths.sort();
        if paths.is_empty() {
            Err(ReportError::EmptyDataset(root.to_path_buf()))
        } else {
            Ok(paths)
        }
    }

    /// Read a required JSON object field.
    pub fn require_object<'a>(map: &'a Map, key: &str, path: &Path) -> Result<&'a Map> {
        required_value(map, key, path).and_then(|value| match value {
            Value::Object(object) => Ok(object),
            other => Err(invalid_type(path, key, "object", other)),
        })
    }

    /// Read a required unsigned integer JSON field.
    pub fn require_u64(map: &Map, key: &str, path: &Path) -> Result<u64> {
        let value = required_value(map, key, path)?;
        value
            .as_u64()
            .ok_or_else(|| invalid_type(path, key, "u64", value))
    }

    /// Read a required floating-point JSON field.
    pub fn require_f64(map: &Map, key: &str, path: &Path) -> Result<f64> {
        let value = required_value(map, key, path)?;
        value
            .as_f64()
            .ok_or_else(|| invalid_type(path, key, "f64", value))
    }

    /// Read a required owned string JSON field.
    pub fn require_string(map: &Map, key: &str, path: &Path) -> Result<String> {
        let value = required_value(map, key, path)?;
        match value {
            Value::String(string) => Ok(string.clone()),
            other => Err(invalid_type(path, key, "string", other)),
        }
    }

    fn required_value<'a>(map: &'a Map, key: &str, path: &Path) -> Result<&'a Value> {
        map.get(key).ok_or_else(|| ReportError::MissingField {
            path: path.to_path_buf(),
            field: key.into(),
        })
    }

    fn invalid_type(
        path: &Path,
        field: &str,
        expected: &'static str,
        value: &Value,
    ) -> ReportError {
        ReportError::InvalidType {
            path: path.to_path_buf(),
            field: field.into(),
            expected,
            actual: value_type(value),
        }
    }

    /// Return the canonical diagnostic name of a JSON value's type.
    pub fn value_type(value: &Value) -> &'static str {
        match value {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }
}

const VERGEN_GIT_SHA_ENV: &str = "VERGEN_GIT_SHA";
const VERGEN_CARGO_FEATURES_ENV: &str = "VERGEN_CARGO_FEATURES";
const VERGEN_CARGO_TARGET_TRIPLE_ENV: &str = "VERGEN_CARGO_TARGET_TRIPLE";
const GIT_RERUN_ENV_VARS: &[&str] = &[VERGEN_GIT_SHA_ENV];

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

    let git_dirs = resolve_git_dirs()?;
    read_head_commit_hash(&git_dirs)
}

fn env_git_commit_hash() -> Option<String> {
    let sha = env::var(VERGEN_GIT_SHA_ENV).ok()?;
    let trimmed = sha.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn emit_git_rerun_hints() {
    for env_var in GIT_RERUN_ENV_VARS {
        println!("cargo:rerun-if-env-changed={env_var}");
    }
    if env_git_commit_hash().is_some() {
        return;
    }

    let Some(git_dirs) = resolve_git_dirs() else {
        return;
    };
    for path in git_rerun_paths(&git_dirs) {
        emit_rerun_if_changed(&path);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitDirs {
    worktree: PathBuf,
    common: PathBuf,
}

fn resolve_git_dirs() -> Option<GitDirs> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);
    let (workspace_root, git_entry) = find_git_entry(manifest_dir)?;

    if git_entry.is_dir() {
        return Some(GitDirs {
            worktree: git_entry.clone(),
            common: git_entry,
        });
    }

    let contents = fs::read_to_string(git_entry).ok()?;
    let git_dir = PathBuf::from(parse_gitdir_declaration(&contents)?);
    let worktree = if git_dir.is_absolute() {
        git_dir
    } else {
        workspace_root.join(git_dir)
    };
    let common = resolve_common_git_dir(&worktree);
    Some(GitDirs { worktree, common })
}

fn resolve_common_git_dir(worktree_git_dir: &Path) -> PathBuf {
    let Some(path) = fs::read_to_string(worktree_git_dir.join("commondir"))
        .ok()
        .as_deref()
        .and_then(parse_commondir_declaration)
        .map(PathBuf::from)
    else {
        return worktree_git_dir.to_owned();
    };
    let candidate = if path.is_absolute() {
        path
    } else {
        worktree_git_dir.join(path)
    };
    fs::canonicalize(&candidate).unwrap_or(candidate)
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

fn parse_commondir_declaration(contents: &str) -> Option<&str> {
    let path = contents.trim();
    if path.is_empty() { None } else { Some(path) }
}

fn read_head_commit_hash(git_dirs: &GitDirs) -> Option<String> {
    let head_contents = fs::read_to_string(git_dirs.worktree.join("HEAD")).ok()?;
    parse_head_reference(&head_contents).map_or_else(
        || parse_commit_hash(&head_contents).map(ToOwned::to_owned),
        |reference| read_reference_hash(git_dirs, reference),
    )
}

fn read_reference_hash(git_dirs: &GitDirs, reference: &str) -> Option<String> {
    for root in [&git_dirs.worktree, &git_dirs.common] {
        if let Ok(contents) = fs::read_to_string(root.join(reference))
            && let Some(hash) = parse_commit_hash(&contents)
        {
            return Some(hash.to_owned());
        }
    }

    [&git_dirs.common, &git_dirs.worktree]
        .into_iter()
        .find_map(|root| read_packed_reference_hash(root, reference))
}

fn read_packed_reference_hash(git_dir: &Path, reference: &str) -> Option<String> {
    let packed_refs_contents = fs::read_to_string(git_dir.join("packed-refs")).ok()?;
    parse_packed_ref_hash(&packed_refs_contents, reference).map(ToOwned::to_owned)
}

fn read_head_reference(head_path: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string(head_path).ok()?;
    parse_head_reference(&contents).map(PathBuf::from)
}

fn git_rerun_paths(git_dirs: &GitDirs) -> Vec<PathBuf> {
    let head_path = git_dirs.worktree.join("HEAD");
    let mut paths = Vec::with_capacity(2);
    if head_path.is_file() {
        paths.push(head_path.clone());
    }
    let Some(reference) = read_head_reference(&head_path) else {
        return paths;
    };
    for root in [&git_dirs.worktree, &git_dirs.common] {
        let path = root.join(&reference);
        if path.is_file() {
            paths.push(path);
            return paths;
        }
    }
    for root in [&git_dirs.common, &git_dirs.worktree] {
        let path = root.join("packed-refs");
        if fs::read_to_string(&path).ok().is_some_and(|contents| {
            parse_packed_ref_hash(&contents, reference.to_string_lossy().as_ref()).is_some()
        }) {
            paths.push(path);
            break;
        }
    }
    paths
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

fn emit_rerun_if_changed(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

/// Warn if mutually exclusive FFI features are enabled simultaneously.
pub fn warn_if_ffi_conflict() {
    let ffi_import = std::env::var_os("CARGO_FEATURE_FFI_IMPORT").is_some();
    let ffi_export = std::env::var_os("CARGO_FEATURE_FFI_EXPORT").is_some();

    warn_if_ffi_conflict_with(ffi_import, ffi_export);
}

fn warn_if_ffi_conflict_with(ffi_import: bool, ffi_export: bool) {
    if ffi_import && ffi_export {
        println!("cargo:warning=Features `ffi_export` and `ffi_import` are mutually exclusive");
        println!("cargo:warning=When both active, `ffi_import` feature takes precedence");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let sequence = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "iroha-build-support-{label}-{}-{sequence}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create build-support test directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn test_worktree_git_dirs(label: &str) -> (TestDir, GitDirs) {
        let root = TestDir::new(label);
        let common = root.path().join("common.git");
        let worktree = common.join("worktrees/test");
        fs::create_dir_all(&worktree).expect("create worktree git directory");
        fs::write(worktree.join("commondir"), "../..\n").expect("write commondir");
        let resolved_common = resolve_common_git_dir(&worktree);
        assert_eq!(
            resolved_common,
            fs::canonicalize(common).expect("canonical common git directory")
        );
        (
            root,
            GitDirs {
                worktree,
                common: resolved_common,
            },
        )
    }

    #[test]
    fn emit_git_info_runs() {
        emit_git_info();
    }

    #[test]
    fn git_rerun_env_vars_tracks_git_sha_override() {
        assert_eq!(GIT_RERUN_ENV_VARS, &[VERGEN_GIT_SHA_ENV]);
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
    fn parse_commondir_declaration_trims_and_rejects_empty_paths() {
        assert_eq!(parse_commondir_declaration("../..\n"), Some("../.."));
        assert_eq!(parse_commondir_declaration(" \n"), None);
    }

    #[test]
    fn worktree_head_uses_common_loose_ref_and_watches_existing_inputs() {
        let (_root, git_dirs) = test_worktree_git_dirs("loose-ref");
        let reference = "refs/heads/feature";
        let hash = "6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00";
        let head_path = git_dirs.worktree.join("HEAD");
        let loose_ref_path = git_dirs.common.join(reference);
        fs::create_dir_all(loose_ref_path.parent().expect("loose ref parent"))
            .expect("create loose ref parent");
        fs::write(&head_path, format!("ref: {reference}\n")).expect("write HEAD");
        fs::write(&loose_ref_path, format!("{hash}\n")).expect("write loose ref");

        assert_eq!(read_head_commit_hash(&git_dirs).as_deref(), Some(hash));
        assert_eq!(git_rerun_paths(&git_dirs), [head_path, loose_ref_path]);
    }

    #[test]
    fn worktree_head_uses_common_packed_ref_without_watching_missing_files() {
        let (_root, git_dirs) = test_worktree_git_dirs("packed-ref");
        let reference = "refs/heads/feature";
        let hash = "6f4e5a2d3a9ab7cd61234b1234f8aadeadbeef00";
        let head_path = git_dirs.worktree.join("HEAD");
        let packed_refs_path = git_dirs.common.join("packed-refs");
        fs::write(&head_path, format!("ref: {reference}\n")).expect("write HEAD");
        fs::write(&packed_refs_path, format!("{hash} {reference}\n")).expect("write packed refs");

        assert_eq!(
            read_reference_hash(&git_dirs, reference).as_deref(),
            Some(hash)
        );
        assert_eq!(git_rerun_paths(&git_dirs), [head_path, packed_refs_path]);
        assert!(git_rerun_paths(&git_dirs).iter().all(|path| path.exists()));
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

    #[test]
    fn warn_if_ffi_conflict_emits() {
        warn_if_ffi_conflict_with(true, true);
    }
}
