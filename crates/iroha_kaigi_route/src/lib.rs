//! The Kaigi media hub, and the client that reaches it through a `SoraNet` exit relay.
//!
//! A call's members exchange media that is encrypted end to end. Each member opens one circuit to
//! a relay, and the relay opens one WebSocket to the [`hub`] for that member's session. The hub
//! copies each opaque payload to the sessions it is meant for. It never holds a media key.
//!
//! Every credential, frame and record comes from [`iroha_data_model::soranet::kaigi_route`], which
//! states what each party proves to the others.
//!
//! - [`hub`] admits sessions, enforces the bounds of a channel and fans payloads out. The
//!   `kaigi-hub` executable (feature `hub-cli`) serves it.
//! - `client` (feature `client`) dials a relay, opens the route, authenticates the hub and keeps
//!   the session alive across lease renewals and relay failures.
#[cfg(feature = "client")]
pub mod client;
mod clock;
pub mod hub;
mod random;
mod record;

#[cfg(test)]
mod tests;
