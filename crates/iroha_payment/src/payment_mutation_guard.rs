//! Keep payment workflow mutation selection out of ordinary libraries and dependencies.

#[cfg(all(feature = "mutation-testing", not(test)))]
compile_error!(
    "iroha_payment mutation-testing is test-only; use cargo test -p iroha_payment --lib, never a dependency or library build"
);
