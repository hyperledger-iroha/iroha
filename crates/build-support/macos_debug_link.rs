//! Apple linker policy for the large Core and Torii debug binaries.

use std::{env, process::Command};

const LARGE_FRAME_OPTION: &str = "-no_warn_eh_frame_too_large";

/// Keep both DWARF and compact unwind records. The unoptimized test binaries
/// exceed the 24-bit offset range even without debug symbols. Apple ld falls
/// back to DWARF for the overflow and documents this diagnostic switch for
/// debug builds. Disabling compact unwind itself breaks panic recovery.
pub fn configure() {
    println!("cargo:rerun-if-changed=../build-support/macos_debug_link.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || env::var("PROFILE").as_deref() != Ok("debug")
        || env::var("OPT_LEVEL").as_deref() != Ok("0")
        || env::var_os("HOST") != env::var_os("TARGET")
        || env::var_os("RUSTC_LINKER").is_some()
    {
        return;
    }
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    // Earlier Apple linkers lack this option. Leave their defaults intact.
    if Command::new("xcrun")
        .args(["ld", "-v", LARGE_FRAME_OPTION])
        .output()
        .is_ok_and(|output| output.status.success())
    {
        // link-arg-tests only selects integration targets, not libtest on
        // the library itself. These package-local arguments do not propagate
        // to downstream binaries such as iroha3d.
        println!("cargo:rustc-link-arg=-Wl,{LARGE_FRAME_OPTION}");
    }
}
