//! Keep the shared build identity and reserve the daemon's native startup stack.

fn main() {
    build_support::emit_git_info();
    // Tokio's worker stack setting does not cover the caller of block_on. On MSVC
    // the default 1 MiB initial stack overflows during ordinary validator startup.
    // Match the 8 MiB Tokio minimum, leaving the linker's page commit size alone.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        for daemon in ["iroha3d", "iroha3d_pq"] {
            println!("cargo:rustc-link-arg-bin={daemon}=/STACK:8388608");
        }
    }
}
