//! Fixtures of the paid-session tests.

use std::{sync::Arc, time::SystemTime};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::soranet::vpn::{
    VPN_USAGE_VOUCHER_CONTROL_MAGIC, VpnCellClassV1, VpnCellFlagsV1, VpnExitClassV1,
    VpnFlowLabelV1, VpnHelperTicketV1, VpnPaddedCellV1, VpnTariffV1, VpnUsageVoucherBodyV1,
    VpnUsageVoucherEnvelopeV1, VpnUsageVoucherV1, derive_vpn_session_address_plan_v1,
};
use iroha_primitives::numeric::{Numeric, Quantity};
use norito::codec::Encode as _;

use super::super::{RelayTransportTrust, unix_time_ms};
use crate::{config::VpnConfig, vpn::VpnOverlay};

pub(super) const METERING_SEED: u8 = 0x66;
pub(super) const ISSUER_SEED: u8 = 0x70;
pub(super) const RELAY_SEED: u8 = 0x67;
pub(super) const TICKET_LIFETIME_MS: u64 = 600_000;

/// Bytes that the relay shares with the client and the backend.
pub(super) fn wire(name: &str) -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/soranet_vpn/wire_v1.txt"
    );
    let vectors = std::fs::read_to_string(path).expect("wire vectors");
    let value = vectors
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(" = "))
        .unwrap_or_else(|| panic!("no wire vector {name}"));
    hex::decode(value).expect("hexadecimal wire vector")
}

pub(super) fn now_ms() -> u64 {
    unix_time_ms(SystemTime::now())
}

pub(super) fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
}

pub(super) fn relay_id() -> [u8; 32] {
    key(RELAY_SEED)
        .public_key()
        .try_to_bytes()
        .expect("fixture relay key")
        .1
        .try_into()
        .expect("Ed25519 key length")
}

/// Transport trust with the values of the shared wire vectors.
#[cfg(unix)]
pub(super) fn trust(valid_until_ms: u64) -> Arc<RelayTransportTrust> {
    Arc::new(RelayTransportTrust {
        quic_multiaddr: "/ip4/1.1.1.1/udp/443/quic".to_owned(),
        tls_server_name: "relay.example".to_owned(),
        relay_mldsa65_public_key: [0x02; 1_952],
        tls_spki_sha256: [0x04; 32],
        relay_certificate_sha256: [0x05; 32],
        directory_snapshot_digest: [0x06; 32],
        valid_until_ms,
    })
}

fn nanos(value: u64) -> Quantity {
    Quantity::from_canonical_numeric(Numeric::new(value, 9)).expect("fixture quantity")
}

/// Ticket that is valid for [`TICKET_LIFETIME_MS`] from `opened_ms`.
pub(super) fn ticket(opened_ms: u64) -> VpnHelperTicketV1 {
    ticket_of([0x5a; 16], opened_ms)
}

pub(super) fn ticket_of(session_id: [u8; 16], opened_ms: u64) -> VpnHelperTicketV1 {
    let addresses = derive_vpn_session_address_plan_v1(session_id);
    VpnHelperTicketV1 {
        session_id,
        quote_id: [0x11; 32],
        lease_id: [session_id[0]; 32],
        account_hash: [0x22; 32],
        relay_id: relay_id(),
        payment_tx_hash: [0x44; 32],
        metering_public_key: key(METERING_SEED).public_key().clone(),
        tariff: VpnTariffV1 {
            lease_fee: nanos(10_000_000),
            active_fee_per_minute: nanos(3_180),
            ingress_fee_per_mib: nanos(1_000),
            egress_fee_per_mib: nanos(2_000),
        },
        client_ipv4_address: addresses.client_ipv4_address,
        client_ipv6_address: addresses.client_ipv6_address,
        network_policy_hash: [0x55; 32],
        exit_class: VpnExitClassV1::Standard,
        valid_after_ms: opened_ms,
        expires_at_ms: opened_ms + TICKET_LIFETIME_MS,
    }
}

/// Voucher issued now, or at the start of a ticket that is not valid yet.
pub(super) fn voucher(
    ticket: &VpnHelperTicketV1,
    signer_seed: u8,
    sequence: u64,
    ingress_bytes: u64,
    egress_bytes: u64,
    active_ms: u64,
) -> VpnUsageVoucherV1 {
    voucher_envelope(
        ticket,
        signer_seed,
        sequence,
        ingress_bytes,
        egress_bytes,
        active_ms,
    )
    .voucher
}

pub(super) fn voucher_envelope(
    ticket: &VpnHelperTicketV1,
    signer_seed: u8,
    sequence: u64,
    ingress_bytes: u64,
    egress_bytes: u64,
    active_ms: u64,
) -> VpnUsageVoucherEnvelopeV1 {
    let body = VpnUsageVoucherBodyV1 {
        session_id: ticket.session_id,
        quote_id: ticket.quote_id,
        relay_id: ticket.relay_id,
        sequence,
        ingress_bytes,
        egress_bytes,
        active_ms,
        issued_at_ms: now_ms().max(ticket.valid_after_ms),
    };
    VpnUsageVoucherEnvelopeV1 {
        fee_ceiling: ticket.tariff.fee_ceiling(&body).expect("fixture fee"),
        voucher: VpnUsageVoucherV1::try_sign(body, key(signer_seed).private_key())
            .expect("fixture voucher"),
    }
}

/// Cell as the client of `ticket` sends it.
pub(super) fn client_cell(
    ticket: &VpnHelperTicketV1,
    sequence: u64,
    class: VpnCellClassV1,
    payload: &[u8],
) -> VpnPaddedCellV1 {
    let mut cell = VpnOverlay::from_config(VpnConfig::default())
        .data_cell(
            ticket.session_id,
            VpnFlowLabelV1::for_session(&ticket.session_id),
            sequence,
            0,
            VpnCellFlagsV1::new(false, false, false, false),
            payload.to_vec(),
        )
        .expect("client cell");
    cell.header.class = class;
    cell.header.flags = VpnCellFlagsV1::new(class == VpnCellClassV1::Cover, false, false, false);
    cell.into_padded_frame().expect("padded cell")
}

/// Payload of the control cell that carries `envelope`.
pub(super) fn voucher_payload(envelope: &VpnUsageVoucherEnvelopeV1) -> Vec<u8> {
    [
        VPN_USAGE_VOUCHER_CONTROL_MAGIC.as_slice(),
        &envelope.encode(),
    ]
    .concat()
}

/// Packet of `length` bytes with its length prefix.
pub(super) fn framed(length: usize) -> Vec<u8> {
    let mut bytes = u16::try_from(length)
        .expect("length")
        .to_be_bytes()
        .to_vec();
    bytes.extend((0..length).map(|index| u8::try_from(index % 251).expect("byte")));
    bytes
}

#[cfg(unix)]
pub(super) fn private_directory() -> tempfile::TempDir {
    crate::tests::private_test_tempdir_in(std::env::current_dir().expect("current test directory"))
}

/// Private directory with a path short enough for a Unix socket address.
#[cfg(unix)]
pub(super) fn socket_directory() -> tempfile::TempDir {
    let directory = crate::tests::private_test_tempdir_in(
        std::fs::canonicalize(std::env::temp_dir()).expect("canonical temporary directory"),
    );
    // On macOS the socket inherits its directory's group. Match the backend's
    // peer credentials even if the temporary root has another group.
    std::os::unix::fs::chown(
        directory.path(),
        None,
        Some(rustix::process::getegid().as_raw()),
    )
    .expect("set backend socket fixture group");
    directory
}

#[cfg(unix)]
pub(super) fn create_private_directory(path: &std::path::Path) {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .expect("private directory");
}
