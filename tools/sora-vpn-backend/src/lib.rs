//! Relay-side Sora VPN exit backend.
//!
//! The daemon owns one TUN interface per paid session and the host firewall,
//! NAT and forwarding state those sessions need. Host operations require Unix
//! socket credentials, private replay storage and process groups, so those
//! modules exist only on Unix. The packet, framing and admission rules build
//! and are tested on every host.
pub mod address;
#[cfg(unix)]
pub mod admission;
#[cfg(unix)]
mod command;
#[cfg(unix)]
mod custody;
#[cfg(unix)]
pub mod daemon;
pub mod error;
#[cfg(unix)]
pub mod host;
#[cfg(unix)]
pub mod replay;
#[cfg(unix)]
pub mod session;
#[cfg(unix)]
pub mod tun;
pub mod wire;

#[cfg(test)]
mod test_support;
