//! Client side of the paid SoraNet VPN, without the parts that need privileges or Linux.
//!
//! [`session::Session`] keeps one paid session alive across circuits. It pays through
//! [`payment::Payer`], carries packets with [`tunnel::Circuit`] and reaches the relay with
//! [`quic::QuicConnector`]. [`routes`] decides which host routes a session needs. The controller
//! program adds the tunnel interface, runs the commands and guards the processes.

iroha_crypto::define_soranet_record_io_adapters!(soranet_record_io);

pub mod payment;
pub mod quic;
pub mod routes;
pub mod session;
#[cfg(test)]
mod test_support;
pub mod tunnel;
