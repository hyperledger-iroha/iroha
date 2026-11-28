//! Native fixtures shared by Mochi's core and desktop tests.

use std::{env, fs, path::Path, process::Command};

use iroha_deploy::managed::InstalledRuntime;

/// Install a daemon that accepts the config probe and a worker that exits before listener adoption.
///
/// # Panics
/// Panics if the temporary root already has a bin directory or the native programs cannot be installed.
pub fn listener_handoff_runtime(root: &Path) -> InstalledRuntime {
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let suffix = env::consts::EXE_SUFFIX;
    // Libtest rejects Kagami's worker arguments. The parent observes an actual child exit.
    fs::copy(
        env::current_exe().unwrap(),
        bin.join(format!("kagami{suffix}")),
    )
    .unwrap();
    let source = root.join("config_probe.rs");
    fs::write(
        &source,
        r#"fn main() {
    if std::env::args().any(|arg| arg == "--check-config") {
        println!("{{\"status\":\"ready\"}}");
    } else {
        std::process::exit(1);
    }
}
"#,
    )
    .unwrap();
    let compiled = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition=2024", "-C", "debuginfo=0"])
        .arg(source)
        .arg("-o")
        .arg(bin.join(format!("iroha3d{suffix}")))
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    InstalledRuntime::from_directory(&bin).unwrap()
}
