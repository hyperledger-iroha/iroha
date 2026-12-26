//! The authenticated bootstrap the relay sends before any packet.
//!
//! `fixtures/soranet_vpn/wire_v1.txt` pins these bytes for the relay, the
//! backend and the client.
use crate::{
    address::{cidr_contains_ip, parse_cidr, parse_cidr_list},
    error::BackendError,
};
use iroha_data_model::soranet::vpn_packet::VpnClientAddressesV1;
use norito::{
    DecodeLimits,
    codec::{Decode, Encode},
};
use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

/// Prefix of every bootstrap frame.
pub const VPN_BACKEND_BOOTSTRAP_MAGIC: &[u8; 8] = b"SVPNBE1\0";
/// Status byte for an accepted session. Any other value is a refusal.
pub const VPN_BACKEND_STATUS_READY: u8 = 1;
/// Largest accepted distance between the sender's clock and this host's clock.
pub const VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS: u64 = 60_000;
const VPN_BACKEND_BOOTSTRAP_MAX_TUNNEL_ADDRESSES_V1: usize = 8;
const VPN_BACKEND_BOOTSTRAP_MAX_SESSION_ROUTES_V1: usize = 8;
const VPN_BACKEND_BOOTSTRAP_MAX_CIDR_BYTES_V1: usize = 64;
const VPN_BACKEND_BOOTSTRAP_SESSION_ID_HEX_BYTES_V1: usize = 32;
const VPN_BACKEND_BOOTSTRAP_DECODE_LIMITS_V1: DecodeLimits =
    DecodeLimits::new(16, 2 * 1024, 64, 32 * 1024, 8);

/// Network parameters of one session.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
pub struct VpnBackendBootstrap {
    /// Canonical lowercase session identifier.
    pub session_id_hex: String,
    /// Server-side tunnel addresses.
    pub server_tunnel_addresses: Vec<String>,
    /// Assigned client IPv4 address.
    pub client_ipv4_address: [u8; 4],
    /// Assigned client IPv6 address.
    pub client_ipv6_address: [u8; 16],
    /// Subnets routed into the tunnel.
    pub session_routes: Vec<String>,
    /// Tunnel MTU, or zero for the backend default.
    pub mtu_bytes: u16,
}
/// A bootstrap with the proof that the paired relay sent it recently and once.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
#[norito(decode_from_slice)]
pub struct VpnBackendBootstrapEnvelope {
    /// Session parameters.
    pub bootstrap: VpnBackendBootstrap,
    /// Sender wall clock in Unix milliseconds.
    pub timestamp_ms: u64,
    /// Fresh random value.
    pub nonce: [u8; 16],
    /// Keyed BLAKE3 over the fields above.
    pub mac: [u8; 32],
}
impl VpnBackendBootstrapEnvelope {
    /// Decodes the bounded frame payload and checks its parameters.
    ///
    /// The caller must still authenticate the envelope.
    pub(crate) fn decode_payload(payload: &[u8]) -> Result<Self, BackendError> {
        let envelope: Self = norito::codec::decode_exact_from_slice_with_limits(
            payload,
            VPN_BACKEND_BOOTSTRAP_DECODE_LIMITS_V1,
        )
        .map_err(|error| {
            BackendError::InvalidConfig(format!("invalid backend bootstrap: {error}"))
        })?;
        validate_bootstrap_semantics(&envelope.bootstrap)?;
        Ok(envelope)
    }
}
pub(crate) fn validate_bootstrap_semantics(
    bootstrap: &VpnBackendBootstrap,
) -> Result<(), BackendError> {
    if bootstrap.session_id_hex.len() != VPN_BACKEND_BOOTSTRAP_SESSION_ID_HEX_BYTES_V1
        || !bootstrap
            .session_id_hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        || bootstrap.session_id_hex.bytes().all(|byte| byte == b'0')
    {
        return Err(BackendError::InvalidConfig(format!(
            "bootstrap session_id_hex must be exactly {VPN_BACKEND_BOOTSTRAP_SESSION_ID_HEX_BYTES_V1} canonical, non-zero lowercase hexadecimal bytes"
        )));
    }
    validate_bootstrap_cidr_list(
        "server_tunnel_addresses",
        &bootstrap.server_tunnel_addresses,
        VPN_BACKEND_BOOTSTRAP_MAX_TUNNEL_ADDRESSES_V1,
    )?;
    validate_bootstrap_cidr_list(
        "session_routes",
        &bootstrap.session_routes,
        VPN_BACKEND_BOOTSTRAP_MAX_SESSION_ROUTES_V1,
    )?;
    let client_addresses = VpnClientAddressesV1 {
        ipv4: Ipv4Addr::from(bootstrap.client_ipv4_address),
        ipv6: Ipv6Addr::from(bootstrap.client_ipv6_address),
    };
    if client_addresses.ipv4.is_unspecified()
        || client_addresses.ipv4.is_multicast()
        || client_addresses.ipv6.is_unspecified()
        || client_addresses.ipv6.is_multicast()
    {
        return Err(BackendError::InvalidConfig(
            "bootstrap client tunnel addresses must be exact unicast IPv4 and IPv6 addresses"
                .to_owned(),
        ));
    }
    let routes = parse_cidr_list(&bootstrap.session_routes)?;
    if !routes
        .iter()
        .any(|route| cidr_contains_ip(route, IpAddr::V4(client_addresses.ipv4)))
        || !routes
            .iter()
            .any(|route| cidr_contains_ip(route, IpAddr::V6(client_addresses.ipv6)))
    {
        return Err(BackendError::InvalidConfig(
            "bootstrap client tunnel addresses must belong to their authenticated session routes"
                .to_owned(),
        ));
    }
    Ok(())
}
fn validate_bootstrap_cidr_list(
    label: &str,
    values: &[String],
    maximum: usize,
) -> Result<(), BackendError> {
    if values.is_empty() || values.len() > maximum {
        return Err(BackendError::InvalidConfig(format!(
            "bootstrap {label} must contain 1..={maximum} entries"
        )));
    }
    let mut canonical = HashSet::with_capacity(values.len());
    for value in values {
        if value.len() > VPN_BACKEND_BOOTSTRAP_MAX_CIDR_BYTES_V1 {
            return Err(BackendError::InvalidConfig(format!(
                "bootstrap {label} entry exceeds the {VPN_BACKEND_BOOTSTRAP_MAX_CIDR_BYTES_V1}-byte limit"
            )));
        }
        let parsed = parse_cidr(value)?;
        let rendered = parsed.render();
        if rendered != *value {
            return Err(BackendError::InvalidConfig(format!(
                "bootstrap {label} entry `{value}` is not a canonical CIDR"
            )));
        }
        if !canonical.insert(rendered) {
            return Err(BackendError::InvalidConfig(format!(
                "bootstrap {label} contains a duplicate CIDR"
            )));
        }
    }
    Ok(())
}
/// Computes the MAC that binds a bootstrap to its timestamp and nonce.
#[must_use]
pub fn vpn_backend_bootstrap_mac(
    secret: &[u8; 32],
    bootstrap: &VpnBackendBootstrap,
    timestamp_ms: u64,
    nonce: &[u8; 16],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(secret);
    hasher.update(b"soranet-vpn-backend-bootstrap-v1");
    hasher.update(&bootstrap.encode());
    hasher.update(&timestamp_ms.to_be_bytes());
    hasher.update(nonce);
    *hasher.finalize().as_bytes()
}
pub(crate) fn bootstrap_mac_matches(expected: &[u8; 32], candidate: &[u8; 32]) -> bool {
    blake3::Hash::from_bytes(*expected) == blake3::Hash::from_bytes(*candidate)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{bootstrap, wire};
    #[test]
    fn the_relay_bootstrap_matches_its_wire_vector() {
        let frame = wire("backend_bootstrap_frame");
        let (header, payload) = frame.split_at(10);
        assert_eq!(&header[..8], VPN_BACKEND_BOOTSTRAP_MAGIC);
        let length = u16::from_be_bytes([header[8], header[9]]);
        assert_eq!(usize::from(length), payload.len());
        let envelope = VpnBackendBootstrapEnvelope::decode_payload(payload).expect("bootstrap");
        assert_eq!(envelope.encode(), payload);
        assert_eq!(envelope.timestamp_ms, 2_000);
        assert_eq!(envelope.nonce, [6; 16]);
        assert_eq!(envelope.bootstrap.session_id_hex, "11".repeat(16));
        assert_eq!(envelope.bootstrap.mtu_bytes, 1_280);
        assert_eq!(
            vpn_backend_bootstrap_mac(&[0x42; 32], &envelope.bootstrap, 2_000, &[6; 16]),
            envelope.mac
        );
    }
    #[test]
    fn bootstrap_semantics_bound_privileged_network_operations() {
        let bootstrap = bootstrap();
        validate_bootstrap_semantics(&bootstrap).expect("bounded canonical bootstrap");

        let mut oversized_routes = bootstrap.clone();
        oversized_routes.session_routes =
            vec!["10.10.0.0/30".to_owned(); VPN_BACKEND_BOOTSTRAP_MAX_SESSION_ROUTES_V1 + 1];
        assert!(validate_bootstrap_semantics(&oversized_routes).is_err());

        let mut oversized_address = bootstrap.clone();
        oversized_address.server_tunnel_addresses = vec![format!(
            "10.10.0.1/30{}",
            "0".repeat(VPN_BACKEND_BOOTSTRAP_MAX_CIDR_BYTES_V1)
        )];
        assert!(validate_bootstrap_semantics(&oversized_address).is_err());

        let mut uppercase_session = bootstrap.clone();
        uppercase_session.session_id_hex = "AABBCCDDAABBCCDDAABBCCDDAABBCCDD".to_owned();
        assert!(validate_bootstrap_semantics(&uppercase_session).is_err());

        let mut outside_authenticated_routes = bootstrap;
        outside_authenticated_routes.client_ipv4_address = [10, 10, 1, 2];
        assert!(validate_bootstrap_semantics(&outside_authenticated_routes).is_err());
    }
    #[test]
    fn bootstrap_mac_comparison_rejects_every_changed_digest() {
        let expected = [0xA5; 32];
        assert!(bootstrap_mac_matches(&expected, &expected));
        for index in 0..expected.len() {
            let mut changed = expected;
            changed[index] ^= 1;
            assert!(!bootstrap_mac_matches(&expected, &changed));
        }
    }
}
