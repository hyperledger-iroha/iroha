//! Paid VPN sessions.
//!
//! [`service`] admits, resumes and settles sessions, [`ledger`] and [`meter`] count and limit
//! their usage, [`store`] and [`spool`] keep them on disk, and [`bridge`] moves packets between
//! the protected [`stream`] of a circuit and the local [`backend`].

mod backend;
mod bridge;
mod ledger;
mod meter;
mod service;
mod spool;
mod store;
mod stream;
#[cfg(test)]
mod test_support;
#[cfg(all(test, unix))]
mod tests;

pub(super) use service::{PendingVpnOpen, VpnCircuit, VpnOpenError, VpnService};
pub(super) use stream::VpnTunnelIo;
