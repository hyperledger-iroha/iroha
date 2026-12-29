//! Embeddable Iroha daemon launcher and runtime-provider injection surface.
//!
//! The stock binaries and deployment-owned launchers share this exact implementation. External
//! launchers can provide runtime-only adapters through [`IrohaRuntimeProviderRegistryV1`] without
//! copying daemon startup logic or exposing provider credentials through `iroha_config`.
mod mutation_guard;
mod taira_cut_refusal;

/// Authenticated external software signer service and broker adapters.
#[cfg(feature = "daemon")]
pub mod external_software_signer;
#[cfg(feature = "daemon")]
mod native_check_binding;
/// Offline ML-DSA-65 enrollment and supervised PQ execution vote launcher.
#[cfg(feature = "daemon")]
pub mod pq_launcher;
#[cfg(feature = "daemon")]
mod runtime_credential;
/// Software or optional hardware signing fenced by authenticated custody and completion.
#[cfg(feature = "daemon")]
pub mod signer_operation;
use iroha_model_base::peer::PeerId;
#[cfg(feature = "daemon")]
pub use runtime_credential::RuntimeCredentialErrorV1;
include!("main.rs");

#[cfg(feature = "test-network-disposable-broker")]
pub use amx_relay::crash::install_test_amx_crash;

#[cfg(all(test, feature = "daemon"))]
mod frame_test_support;
