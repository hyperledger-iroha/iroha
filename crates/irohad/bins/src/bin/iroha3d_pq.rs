//! ML-DSA-65 validator and supervised execution vote archive.
fn main() -> std::process::ExitCode {
    irohad::pq_launcher::main_entry(iroha_core::compiled_build_metadata!())
}
