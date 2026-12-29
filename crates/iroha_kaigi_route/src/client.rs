//! A member's way to its call's media hub.
//!
//! [`KaigiRoute`] is one session: one circuit to one `SoraNet` relay, one ticket at a time, one
//! label in the channel. It ends when its lease, its relay or its hub ends. [`KaigiSession`] keeps
//! a member in the channel beyond that. It renews tickets, and it changes to the next relay when a
//! route fails.
//!
//! A signed hub close is distinguished from an interruption or a relay's unsigned reason. Neither
//! ends the member's session. Only its [`TicketSource`] can say that the member is out.
//!
//! Payloads are opaque here. Encrypt them end to end before they reach this module.
use iroha_data_model::soranet::kaigi_route::{KaigiRouteCloseV1, KaigiRouteError};
use std::{io, time::Duration};

mod circuit;
mod relay;
mod route;
mod session;
mod strict;

pub use relay::{AdmissionRequest, IssueAdmission, RelayAdmission, RelayTarget};
pub use route::{KaigiRoute, RelayCircuit, RouteEvent};
pub use session::{
    IssuedTicket, KaigiSession, Retry, SessionConfig, SessionError, SessionEvent, TicketError,
    TicketRequest, TicketSource,
};

/// Why a route could not be opened, or why it ended.
#[derive(Debug, thiserror::Error)]
pub enum RouteError {
    /// A local interruption, relay close or unsigned opening refusal.
    #[error("the Kaigi route was closed: {0:?}")]
    Closed(KaigiRouteCloseV1),
    /// A terminal code signed by the granting hub for this authenticated connection.
    #[error("the Kaigi hub closed the route: {0:?}")]
    HubClosed(KaigiRouteCloseV1),
    /// The caller's grant, ticket, key, payload or revocation is not usable here.
    #[error("unusable Kaigi credential or payload: {0}")]
    Credential(#[from] KaigiRouteError),
    /// The current ticket does not permit a payload to every session.
    #[error("the Kaigi ticket does not permit broadcasts")]
    NotPermitted,
    /// The relay's directory entry cannot carry a Kaigi route at this time.
    #[error("unusable SoraNet relay: {0}")]
    Relay(String),
    /// The relay did not authenticate itself, or refused the circuit.
    #[error("the SoraNet circuit failed: {0}")]
    Circuit(String),
    /// The answering hub is not the one that granted the channel.
    #[error("the Kaigi hub did not prove its identity")]
    Hub,
    /// The relay or hub broke the route protocol.
    #[error("the Kaigi route protocol was broken: {0}")]
    Protocol(&'static str),
    /// A step took longer than its limit.
    #[error("the Kaigi route timed out while {0}")]
    Timeout(&'static str),
    /// The network or operating system failed.
    #[error("Kaigi transport failed: {0}")]
    Io(#[from] io::Error),
}

impl RouteError {
    /// Whether a fresh ticket, possibly at another relay, can succeed. No close code rules it out.
    #[must_use]
    pub const fn recoverable(&self) -> bool {
        match self {
            Self::Credential(_) | Self::NotPermitted => false,
            Self::Closed(_)
            | Self::HubClosed(_)
            | Self::Relay(_)
            | Self::Circuit(_)
            | Self::Hub
            | Self::Protocol(_)
            | Self::Timeout(_)
            | Self::Io(_) => true,
        }
    }
}

/// Longest time a route may take for each step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteLimits {
    /// Obtaining the relay's admission credential, including the puzzle.
    pub admission: Duration,
    /// From the first packet to the circuit, and again from the ticket to the joined session.
    pub open: Duration,
    /// Delivering what is queued and the close code.
    pub close: Duration,
}

impl Default for RouteLimits {
    fn default() -> Self {
        Self {
            admission: Duration::from_secs(60),
            open: Duration::from_secs(20),
            close: Duration::from_secs(3),
        }
    }
}

#[cfg(test)]
mod tests;
