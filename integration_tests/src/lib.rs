//! Shared helpers for integration tests.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

/// Shared binary lookup and env-override helpers for CLI integration tests.
#[cfg(feature = "full")]
pub mod binary_resolver;
/// Data availability simulators shared with tooling and docs.
#[cfg(any(feature = "full", feature = "tooling"))]
pub mod da;
/// Bounded HTTP helpers for integration tests.
#[cfg(feature = "full")]
pub mod http;
/// Shared binary resolution helpers for `kagami`-driven localnet tests.
#[cfg(feature = "full")]
pub mod kagami;
/// Prometheus metrics parsing utilities shared by integration tests.
pub mod metrics;
/// Bounded process helpers for integration tests.
#[cfg(feature = "full")]
pub mod process;
/// Sandbox-aware network helpers used across integration test binaries.
#[cfg(feature = "full")]
pub mod sandbox;
/// Capability refusal fixtures and helpers for gateway conformance coverage.
#[cfg(any(feature = "full", feature = "tooling"))]
pub mod sorafs_gateway_capability_refusal;
/// SoraFS gateway conformance harness shared between tests and tooling.
#[cfg(any(feature = "full", feature = "tooling"))]
pub mod sorafs_gateway_conformance;
/// Common synchronization helpers for waiting on blocks and statuses.
#[cfg(feature = "full")]
pub mod sync;
/// Shared timeout parsing helpers for integration tests.
pub mod timeouts;
