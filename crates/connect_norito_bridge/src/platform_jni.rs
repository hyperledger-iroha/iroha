//! Platform-gated JNI exports and their Java conversion helpers.
#![cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    windows
))]
#![allow(clippy::missing_safety_doc)]
use super::*;
use iroha_data_model::{
    isi::privacy::{SubmitPrivacyProofV1, SubmitPrivacyZkX509CertificateV1},
    privacy::{
        PRIVACY_CAPABILITY_ARCHIVE_MAX_BYTES_V1, PrivacyCapabilityArchiveValidationStatusV1,
        PrivacyExact12CapabilityManifestV1, validate_privacy_capability_archive_v1,
    },
};

/// Borrow a native method's JNI environment without letting Rust panics cross FFI.
/// Existing Java exceptions remain pending; unexpected Rust failures become a
/// Java runtime exception and the JNI return type's inert default value.
pub(crate) fn with_java_env<'local, T: Default>(
    mut unowned: jni::EnvUnowned<'local>,
    body: impl FnOnce(&mut jni::Env<'local>) -> T,
) -> T {
    unowned
        .with_env(|env| Ok::<T, jni::errors::Error>(body(env)))
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}
mod account_address;
mod committed_transaction_inclusion;
mod confidential_prover;
mod connect_mlkem;
mod detached_transaction;
mod fi_checkpoint_advance;
mod fi_checkpoint_selection;
mod fi_context_assertion;
mod fi_context_continuation;
mod gpu;
mod instruction_layout;
mod kagemusha_spartan;
#[cfg(all(target_os = "android", feature = "spartan-device-fixture"))]
pub use kagemusha_spartan::Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_confirm as android_fixture_debit_confirm;
mod kagemusha_wallet_advance;
mod kagemusha_wallet_observation;
mod kagemusha_wallet_review;
mod kagemusha_wallet_suffix;
mod native_payment;
mod privacy_intent;
mod privacy_x509_request;
mod zk_x509_holder;

include!("platform_jni/part_1.rs");
include!("platform_jni/part_2.rs");
include!("platform_jni/part_3.rs");
include!("platform_jni/private_settlement.rs");

#[cfg(test)]
mod privacy_capability_network_tests;
