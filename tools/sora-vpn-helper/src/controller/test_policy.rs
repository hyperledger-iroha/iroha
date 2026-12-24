//! A session that the issuer of the unit tests signed.

use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::{
    prelude::{Numeric, Quantity},
    soranet::vpn::{
        VpnExitClassV1, VpnHelperTicketV1, VpnTariffV1, derive_vpn_session_address_plan_v1,
    },
};
use sora_vpn_helper::quic::RelayPins;
use zeroize::Zeroizing;

use crate::controller::{issuer::IssuerKey, policy::SessionPolicy};

/// A moment at which the ticket is valid.
pub(crate) const NOW_MS: u64 = 1_800_000_000_000;
pub(crate) const EXPIRES_AT_MS: u64 = NOW_MS + 60_000;
pub(crate) const SESSION_ID: &str = "00112233445566778899aabbccddeeff";
/// Seed of the key that signs the vouchers.
pub(crate) const METERING_SEED: [u8; 32] = [0x66; 32];

fn key(seed: u8, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], algorithm).expect("fixture key")
}

fn key_bytes(key: &PublicKey) -> Vec<u8> {
    key.try_to_bytes().expect("fixture key").1.to_vec()
}

fn issuer_key() -> KeyPair {
    key(0xaa, Algorithm::Ed25519)
}

/// Text form of [`issuer`], as its file holds it.
pub(crate) fn issuer_text() -> String {
    hex::encode(key_bytes(issuer_key().public_key()))
}

pub(crate) fn issuer() -> IssuerKey {
    IssuerKey::parse(&issuer_text()).expect("issuer")
}

/// Session with a full IPv4 tunnel and one excluded prefix.
pub(crate) fn policy() -> SessionPolicy {
    let mut policy = SessionPolicy {
        session_id: hex::decode(SESSION_ID)
            .expect("session id")
            .try_into()
            .expect("session id"),
        pins: RelayPins {
            endpoint: "/ip4/93.184.216.34/udp/7777/quic".to_owned(),
            relay_id: key_bytes(key(0x44, Algorithm::Ed25519).public_key())
                .try_into()
                .expect("relay key"),
            mldsa65_public_key: key_bytes(key(0x45, Algorithm::MlDsa).public_key()),
            descriptor_commit: [0xcd; 32],
            tls_spki_sha256: [0xab; 32],
            certificate_sha256: [0xef; 32],
            directory_snapshot_digest: [0x42; 32],
            tls_server_name: "relay.example".to_owned(),
        },
        padding_budget_ms: 15,
        pushed_routes: vec!["0.0.0.0/0".parse().expect("network")],
        excluded_routes: vec!["192.0.2.0/24".parse().expect("network")],
        dns_servers: vec![[1, 1, 1, 1].into()],
        ticket_frame: Zeroizing::default(),
    };
    sign(&mut policy);
    policy
}

/// Issue a ticket for the policy as it is now.
pub(crate) fn sign(policy: &mut SessionPolicy) {
    let nanos = |value: u64| {
        Quantity::from_canonical_numeric(Numeric::new(value, 9)).expect("fixture quantity")
    };
    let addresses = derive_vpn_session_address_plan_v1(policy.session_id);
    let ticket = VpnHelperTicketV1 {
        session_id: policy.session_id,
        quote_id: [0x22; 32],
        lease_id: [0x23; 32],
        account_hash: [0x33; 32],
        relay_id: policy.pins.relay_id,
        payment_tx_hash: [0x55; 32],
        metering_public_key: KeyPair::try_from_seed(METERING_SEED.to_vec(), Algorithm::Ed25519)
            .expect("metering key")
            .public_key()
            .clone(),
        tariff: VpnTariffV1 {
            lease_fee: nanos(1_000),
            active_fee_per_minute: nanos(100),
            ingress_fee_per_mib: nanos(7),
            egress_fee_per_mib: nanos(11),
        },
        client_ipv4_address: addresses.client_ipv4_address,
        client_ipv6_address: addresses.client_ipv6_address,
        network_policy_hash: policy.hash().expect("policy hash"),
        exit_class: VpnExitClassV1::Standard,
        valid_after_ms: NOW_MS - 1_000,
        expires_at_ms: EXPIRES_AT_MS,
    };
    let frame = ticket.to_bytes(issuer_key().private_key());
    policy.ticket_frame = Zeroizing::new(frame.as_ref().to_vec());
}

/// The connect payload that a client application writes for the policy.
pub(crate) fn payload(policy: &SessionPolicy) -> String {
    let list = |values: Vec<String>| {
        let quoted: Vec<_> = values.iter().map(|value| format!("\"{value}\"")).collect();
        format!("[{}]", quoted.join(","))
    };
    let texts = |networks: &[sora_vpn_helper::routes::Network]| {
        list(networks.iter().map(ToString::to_string).collect())
    };
    let pins = &policy.pins;
    format!(
        r#"{{"sessionId":"{}","relayEndpoint":"{}","helperTicketHex":"{}","relayIdHex":"{}","relayMlDsa65PublicKeyHex":"{}","descriptorCommitHex":"{}","tlsServerName":"{}","relayTlsSpkiSha256Hex":"{}","relayCertificateSha256Hex":"{}","directorySnapshotDigestHex":"{}","paddingBudgetMs":{},"routePushes":{},"excludedRoutes":{},"dnsServers":{},"tunnelAddresses":{},"mtuBytes":1280,"meteringPrivateKeySeedHex":"{}"}}"#,
        hex::encode(policy.session_id),
        pins.endpoint,
        hex::encode(policy.ticket_frame.as_slice()),
        hex::encode(pins.relay_id),
        hex::encode(&pins.mldsa65_public_key),
        hex::encode(pins.descriptor_commit),
        pins.tls_server_name,
        hex::encode(pins.tls_spki_sha256),
        hex::encode(pins.certificate_sha256),
        hex::encode(pins.directory_snapshot_digest),
        policy.padding_budget_ms,
        texts(&policy.pushed_routes),
        texts(&policy.excluded_routes),
        list(policy.dns_servers.iter().map(ToString::to_string).collect()),
        list(policy.tunnel_addresses()),
        hex::encode(METERING_SEED),
    )
}
