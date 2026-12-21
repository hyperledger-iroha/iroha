//! Iroha 3 daemon binary.
fn main() {
    irohad::main_entry(iroha_core::compiled_build_metadata!());
}

#[cfg(all(test, windows, target_env = "msvc"))]
#[path = "../startup_stack_tests.rs"]
mod startup_stack_tests;
