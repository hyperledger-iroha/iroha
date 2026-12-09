//! Build script configuring dynamic linker flags for the JS host crate.
fn emit_source_revision_rerun() {
    println!("cargo:rerun-if-env-changed=IROHA_GIT_COMMIT_HASH");
}
#[cfg(target_os = "macos")]
fn main() {
    emit_source_revision_rerun();
    // Node supplies the add-on's Node-API symbols when loading the cdylib.
    println!("cargo:rustc-link-arg-cdylib=-undefined");
    println!("cargo:rustc-link-arg-cdylib=dynamic_lookup");
}
#[cfg(all(target_family = "unix", not(target_os = "macos")))]
fn main() {
    emit_source_revision_rerun();
    // The Node process supplies the add-on's Node-API symbols on other Unix targets.
    println!("cargo:rustc-link-arg-cdylib=-Wl,--unresolved-symbols=ignore-all");
}
#[cfg(not(target_family = "unix"))]
fn main() {
    emit_source_revision_rerun();
}
