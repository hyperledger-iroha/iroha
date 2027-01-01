//! Extract the standalone verifier from the same git revision as the prover.

use std::{env, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=prepare.py");
    println!("cargo::rerun-if-env-changed=CARGO_HOME");
    println!("cargo::rustc-check-cfg=cfg(kernel_cargo_build)");
    println!("cargo::rustc-cfg=kernel_cargo_build");
    let status = Command::new("python3")
        .args(["prepare.py", "--output"])
        .arg(env::var_os("OUT_DIR").expect("Cargo supplies OUT_DIR"))
        .status()
        .expect("Python 3 is required to prepare the pinned XMSS kernel");
    assert!(status.success(), "Failed to prepare the pinned XMSS kernel");
}
