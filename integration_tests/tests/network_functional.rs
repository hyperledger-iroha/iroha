//! Grouped integration harness for network churn and functional network scenarios.
#[path = "concurrency.rs"]
mod concurrency;
#[path = "extra_functional/mod.rs"]
mod extra_functional;
#[cfg(feature = "privacy-release-evidence")]
#[path = "kaigi_privacy_network.rs"]
mod kaigi_privacy_network;
#[path = "observer_sync.rs"]
mod observer_sync;
#[cfg(feature = "stark-network-tests")]
#[path = "privacy_exact12_activation_network.rs"]
mod privacy_exact12_activation_network;
#[cfg(feature = "privacy-release-evidence")]
#[path = "privacy_exact12_jindo_network.rs"]
mod privacy_exact12_jindo_network;
#[cfg(any(feature = "privacy-release-evidence", feature = "stark-network-tests"))]
#[path = "privacy_exact12_network_support.rs"]
mod privacy_exact12_network_support;
#[cfg(feature = "privacy-release-evidence")]
#[path = "privacy_exact12_orchard_pq_masp_network.rs"]
mod privacy_exact12_orchard_pq_masp_network;
#[cfg(feature = "privacy-release-evidence")]
#[path = "privacy_exact12_retained_network.rs"]
mod privacy_exact12_retained_network;
#[cfg(feature = "privacy-release-evidence")]
#[path = "privacy_exact12_zk_ams_vega_network.rs"]
mod privacy_exact12_zk_ams_vega_network;
#[cfg(feature = "privacy-release-evidence")]
#[path = "privacy_exact12_zk_x509_network.rs"]
mod privacy_exact12_zk_x509_network;
#[path = "retained_kura.rs"]
mod retained_kura;
#[path = "staking_genesis.rs"]
mod staking_genesis;
#[path = "support/status_poll.rs"]
mod status_poll;
#[cfg(feature = "stark-network-tests")]
#[path = "zk_ace_localnet.rs"]
mod zk_ace_localnet;
