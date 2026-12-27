//! Kotodama + IVM example runner with optional external tool coverage.
//!
//! This integration test compiles examples under `examples/` and runs an entrypoint locally
//! if the external tools `koto` and `iroha` are available on PATH (or specified via
//! environment variables `KOTO_BIN` and `IROHA_BIN`). The tests self-skip when those tools are not
//! present, so they do not fail CI on hosts without the local Kotodama toolchain.
//!
//! Run manually with:
//!   cargo test -p `integration_tests` --test `nexus_and_streaming` `kotodama_examples::` -- --nocapture
use integration_tests::process::{output_with_timeout, process_timeout, status_with_timeout};
use std::{
    env, fs,
    path::{Path, PathBuf},
};
fn on_path(bin: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for p in env::split_paths(&path) {
        let candidate = p.join(bin);
        if candidate.is_file() && is_executable(&candidate) {
            return Some(candidate);
        }
        // Windows: add .exe fallback
        #[cfg(windows)]
        {
            let candidate_exe = p.join(format!("{}.exe", bin));
            if candidate_exe.is_file() && is_executable(&candidate_exe) {
                return Some(candidate_exe);
            }
        }
    }
    None
}
#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}
#[cfg(windows)]
fn is_executable(p: &Path) -> bool {
    p.extension().map(|e| e == "exe").unwrap_or(false)
}
fn tool(variable: &str, name: &str) -> Option<PathBuf> {
    iroha_test_network::require_development_process_mode()
        .expect("optional external tools require a development invocation");
    let tool = env::var(variable)
        .ok()
        .map(PathBuf::from)
        .or_else(|| on_path(name));
    if tool.is_none() {
        eprintln!("Skipping: {variable} not set and {name} not found on PATH");
    }
    tool
}
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}
// Koto publishes the executable and content-addressed sidecars below the same
// directory. Each invocation owns that directory until its last reader exits.
struct ExampleOutput {
    _directory: tempfile::TempDir,
    artifact: PathBuf,
}
impl ExampleOutput {
    fn new(example: &str) -> Self {
        let directory = tempfile::tempdir().expect("create isolated compiler output directory");
        let artifact = directory.path().join(format!("{example}.to"));
        Self {
            _directory: directory,
            artifact,
        }
    }
}
#[test]
fn simultaneous_hello_builds_own_separate_output_directories() {
    let first = ExampleOutput::new("hello");
    let second = ExampleOutput::new("hello");
    assert_eq!(first.artifact.file_name(), second.artifact.file_name());
    assert_ne!(first.artifact.parent(), second.artifact.parent());
    let first_path = first.artifact.clone();
    fs::write(&first_path, b"first").unwrap();
    fs::write(&second.artifact, b"second").unwrap();
    drop(first);
    assert!(!first_path.exists());
    assert_eq!(fs::read(&second.artifact).unwrap(), b"second");
}
fn compile(koto: &Path, example: &str) -> ExampleOutput {
    let source = root().join(format!("examples/{example}/{example}.ko"));
    let output = ExampleOutput::new(example);
    let mut command =
        iroha_test_network::development_process_command(koto).expect("select development tool");
    command
        .arg("build")
        .arg(&source)
        .arg("--out")
        .arg(&output.artifact);
    let status = status_with_timeout(command, process_timeout()).expect("failed to spawn koto");
    assert!(status.success(), "koto build failed: {status:?}");
    output
}
/// Run one entrypoint locally and require the debugger to report success.
fn debug_call(iroha: &Path, artifact: &Path, entrypoint: &str) {
    let mut command =
        iroha_test_network::development_process_command(iroha).expect("select development tool");
    command
        .arg("--config")
        .arg(root().join("defaults/client.toml"))
        .arg("--output-format")
        .arg("json")
        .args(["contract", "debug-call", "--code-file"])
        .arg(artifact)
        .args(["--entrypoint", entrypoint]);
    let output = output_with_timeout(command, process_timeout()).expect("failed to spawn iroha");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("\"ok\": true"),
        "debug-call failed: status={:?}\nstdout=\n{stdout}\nstderr=\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn builds_of_the_same_example_have_independent_outputs() {
    let Some(koto) = tool("KOTO_BIN", "koto") else {
        return;
    };
    let first = compile(&koto, "hello");
    let second = compile(&koto, "hello");
    assert_ne!(first.artifact, second.artifact);
    let bytes = fs::read(&first.artifact).unwrap();
    drop(first);
    assert_eq!(fs::read(&second.artifact).unwrap(), bytes);
}
#[test]
fn compile_and_run_hello() {
    let (Some(koto), Some(iroha)) = (tool("KOTO_BIN", "koto"), tool("IROHA_BIN", "iroha")) else {
        return;
    };
    let output = compile(&koto, "hello");
    debug_call(&iroha, &output.artifact, "hajimari");
}
#[test]
fn inspect_hello() {
    let (Some(koto), Some(iroha)) = (tool("KOTO_BIN", "koto"), tool("IROHA_BIN", "iroha")) else {
        return;
    };
    let compiled = compile(&koto, "hello");
    let mut command =
        iroha_test_network::development_process_command(&iroha).expect("select development tool");
    command
        .args([
            "--output-format",
            "json",
            "tools",
            "ivm",
            "manifest-gen",
            "--file",
        ])
        .arg(&compiled.artifact);
    let output = output_with_timeout(command, process_timeout()).expect("failed to spawn iroha");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("code_hash") && stdout.contains("abi_hash"),
        "manifest-gen failed: status={:?}\nstdout=\n{stdout}\nstderr=\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn compile_and_run_nft() {
    let (Some(koto), Some(iroha)) = (tool("KOTO_BIN", "koto"), tool("IROHA_BIN", "iroha")) else {
        return;
    };
    let output = compile(&koto, "nft");
    debug_call(&iroha, &output.artifact, "create");
}
