//! Fixtures of the unit tests, and a scripted relay and tunnel interface in memory.

use std::{
    collections::VecDeque,
    future::Future,
    io,
    net::{Ipv4Addr, Ipv6Addr},
    pin::Pin,
    sync::Mutex,
};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::prelude::{Numeric, Quantity};
use iroha_data_model::soranet::{
    vpn::{
        VPN_USAGE_VOUCHER_CONTROL_MAGIC, VpnCellClassV1, VpnCellFlagsV1, VpnCellHeaderV1,
        VpnCellV1, VpnCellViewV1, VpnExitClassV1, VpnFlowLabelV1, VpnHelperTicketV1,
        VpnPaddedCellV1, VpnTariffV1, VpnUsageVoucherEnvelopeV1,
        derive_vpn_session_address_plan_v1,
    },
    vpn_packet::{VPN_PACKET_PREFIX_LEN, VpnClientAddressesV1, VpnPacketStreamDecoder},
    vpn_session::{
        VPN_SESSION_ATTACH_CONTROL_MAGIC, VPN_SESSION_CLOSE_CONTROL_MAGIC, VpnCircuitEndV1,
        VpnSessionTermsV1,
    },
};
use norito::codec::Decode as _;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream},
    sync::{Notify, oneshot},
};
use zeroize::Zeroizing;

use crate::{
    payment::{CreditCaps, Payer},
    tunnel::{CellIdentity, CircuitIo, PacketDevice},
};

pub(crate) const METERING_SEED: u8 = 0x66;
const ISSUER_SEED: u8 = 0x70;
pub(crate) const TICKET_LIFETIME_MS: u64 = 600_000;
/// Start of the ticket in tests that need no other clock.
pub(crate) const OPENED_MS: u64 = 1_000_000;

pub(crate) fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
}

/// Ticket that is valid for [`TICKET_LIFETIME_MS`] from `opened_ms`.
pub(crate) fn ticket(opened_ms: u64) -> VpnHelperTicketV1 {
    let nanos = |value: u64| {
        Quantity::from_canonical_numeric(Numeric::new(value, 9)).expect("fixture quantity")
    };
    let session_id = [0x5a; 16];
    let addresses = derive_vpn_session_address_plan_v1(session_id);
    VpnHelperTicketV1 {
        session_id,
        quote_id: [0x11; 32],
        lease_id: [0x5a; 32],
        account_hash: [0x22; 32],
        relay_id: [0x33; 32],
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

pub(crate) fn ticket_frame(ticket: &VpnHelperTicketV1) -> Zeroizing<Vec<u8>> {
    let frame = ticket.to_bytes(key(ISSUER_SEED).private_key());
    Zeroizing::new(frame.as_ref().to_vec())
}

pub(crate) fn payer(opened_ms: u64) -> Payer {
    payer_with(opened_ms, CreditCaps::default())
}

pub(crate) fn payer_with(opened_ms: u64, caps: CreditCaps) -> Payer {
    let ticket = ticket(opened_ms);
    let frame = ticket_frame(&ticket);
    Payer::new(&[METERING_SEED; 32], ticket, frame, caps).expect("payer")
}

/// Bytes that the client shares with the relay and the backend.
pub(crate) fn wire(name: &str) -> Vec<u8> {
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

pub(crate) fn addresses() -> VpnClientAddressesV1 {
    let ticket = ticket(OPENED_MS);
    VpnClientAddressesV1 {
        ipv4: Ipv4Addr::from(ticket.client_ipv4_address),
        ipv6: Ipv6Addr::from(ticket.client_ipv6_address),
    }
}

pub(crate) fn identity() -> CellIdentity {
    CellIdentity::new(ticket(OPENED_MS).session_id, 10)
}

/// Terms of a session without usage, with a window that a test passes quickly.
pub(crate) fn terms() -> VpnSessionTermsV1 {
    VpnSessionTermsV1 {
        credit_bytes: 16_000,
        credit_active_ms: 15_000,
        used_ingress_bytes: 0,
        used_egress_bytes: 0,
        used_active_ms: 0,
        newest_voucher: None,
    }
}

/// Packet of `length` bytes that passes the shared filter for its addresses.
pub(crate) fn ipv4_packet(source: Ipv4Addr, destination: Ipv4Addr, length: u16) -> Vec<u8> {
    let mut packet = vec![0_u8; usize::from(length)];
    packet[0] = 0x45;
    packet[2..4].copy_from_slice(&length.to_be_bytes());
    packet[6] = 0x40;
    packet[8..10].copy_from_slice(&[64, 17]);
    packet[12..16].copy_from_slice(&source.octets());
    packet[16..20].copy_from_slice(&destination.octets());
    let mut sum: u32 = packet[..20]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u32::from(u16::from_be_bytes(*word)))
        .sum();
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    let checksum = !u16::try_from(sum).expect("a folded sum");
    packet[10..12].copy_from_slice(&checksum.to_be_bytes());
    packet
}

pub(crate) type RelayReader = tokio::io::ReadHalf<DuplexStream>;
pub(crate) type RelayWriter = tokio::io::WriteHalf<DuplexStream>;
pub(crate) type RelayEnded = Pin<Box<dyn Future<Output = Option<VpnCircuitEndV1>> + Send>>;
pub(crate) type TestCircuit = CircuitIo<RelayReader, RelayWriter, RelayEnded>;

/// A circuit in memory, and the relay at its other end.
pub(crate) fn circuit() -> (TestCircuit, RelaySide) {
    let (client, stream) = tokio::io::duplex(16 * 1_024);
    let (reader, writer) = tokio::io::split(client);
    let (ending, ended) = oneshot::channel();
    let circuit = CircuitIo {
        reader,
        writer,
        ended: Box::pin(async { ended.await.ok().flatten() }) as RelayEnded,
    };
    let relay = RelaySide {
        stream,
        ending,
        packets: VpnPacketStreamDecoder::new(1_280),
    };
    (circuit, relay)
}

/// Scripted relay.
pub(crate) struct RelaySide {
    stream: DuplexStream,
    ending: oneshot::Sender<Option<VpnCircuitEndV1>>,
    packets: VpnPacketStreamDecoder,
}

impl RelaySide {
    async fn receive(&mut self) -> (VpnCellClassV1, Vec<u8>) {
        let mut frame = VpnPaddedCellV1::zeroed();
        self.stream
            .read_exact(frame.as_mut())
            .await
            .expect("a complete cell");
        let cell = VpnCellViewV1::parse(frame.as_ref(), VpnFlowLabelV1::MAX_BITS).expect("cell");
        assert_eq!(cell.header.circuit_id, ticket(OPENED_MS).session_id);
        (cell.header.class, cell.payload.to_vec())
    }

    async fn expect_control(&mut self) -> Vec<u8> {
        let (class, payload) = self.receive().await;
        assert!(class == VpnCellClassV1::Control, "a control cell");
        payload
    }

    pub(crate) async fn expect_attach(&mut self) {
        assert_eq!(
            self.expect_control().await,
            VPN_SESSION_ATTACH_CONTROL_MAGIC
        );
    }

    pub(crate) async fn expect_attach_and_send(&mut self, terms: &VpnSessionTermsV1) {
        self.expect_attach().await;
        let payload = terms.to_control_payload();
        self.send_cell(identity(), VpnCellClassV1::Control, &payload)
            .await;
    }

    pub(crate) async fn expect_voucher(&mut self) -> VpnUsageVoucherEnvelopeV1 {
        let payload = self.expect_control().await;
        let mut body = payload
            .strip_prefix(VPN_USAGE_VOUCHER_CONTROL_MAGIC.as_slice())
            .expect("a voucher");
        VpnUsageVoucherEnvelopeV1::decode(&mut body).expect("envelope")
    }

    /// Read the close cell, after vouchers that were still under way, and answer as a relay that
    /// has ended the session.
    pub(crate) async fn expect_close_and_confirm(mut self) {
        loop {
            let payload = self.expect_control().await;
            if payload == VPN_SESSION_CLOSE_CONTROL_MAGIC {
                break;
            }
            assert!(payload.starts_with(VPN_USAGE_VOUCHER_CONTROL_MAGIC));
        }
        assert_eq!(self.stream.read(&mut [0]).await.expect("end"), 0);
        self.end(Some(VpnCircuitEndV1::Closed));
    }

    pub(crate) async fn receive_packet(&mut self) -> Vec<u8> {
        loop {
            if let Some(packet) = self.packets.next_packet().expect("packet stream") {
                return packet.packet().to_vec();
            }
            let (class, payload) = self.receive().await;
            assert!(class == VpnCellClassV1::Data, "a data cell");
            self.packets.push(&payload);
        }
    }

    pub(crate) async fn send_packet(&mut self, packet: &[u8]) {
        let length = u16::try_from(packet.len()).expect("length");
        let mut framed = length.to_be_bytes().to_vec();
        assert_eq!(framed.len(), VPN_PACKET_PREFIX_LEN);
        framed.extend_from_slice(packet);
        for chunk in framed.chunks(VpnCellV1::max_payload_len()) {
            self.send_cell(identity(), VpnCellClassV1::Data, chunk)
                .await;
        }
    }

    pub(crate) async fn send_cover(&mut self) {
        self.send_cell(identity(), VpnCellClassV1::Cover, b"").await;
    }

    pub(crate) async fn send_cell(
        &mut self,
        identity: CellIdentity,
        class: VpnCellClassV1,
        payload: &[u8],
    ) {
        let cover = class == VpnCellClassV1::Cover;
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class,
                flags: VpnCellFlagsV1::new(cover, false, false, false),
                circuit_id: identity.session_id(),
                flow_label: VpnFlowLabelV1::for_session(&identity.session_id()),
                sequence: 0,
                ack: 0,
                padding_budget_ms: 10,
                payload_len: 0,
            },
            payload: payload.to_vec(),
        };
        let frame = cell.into_padded_frame().expect("cell");
        self.stream.write_all(frame.as_ref()).await.expect("write");
    }

    pub(crate) fn end(self, reason: Option<VpnCircuitEndV1>) {
        let _ = self.ending.send(reason);
    }
}

/// Tunnel interface in memory.
#[derive(Default)]
pub(crate) struct MemoryDevice {
    state: Mutex<DeviceState>,
    changed: Notify,
}

#[derive(Default)]
struct DeviceState {
    from_host: VecDeque<Vec<u8>>,
    to_host: VecDeque<Vec<u8>>,
    failed: bool,
}

impl MemoryDevice {
    /// Let the host send a packet into the tunnel.
    pub(crate) fn offer(&self, packet: &[u8]) {
        self.change(|state| state.from_host.push_back(packet.to_vec()));
    }

    /// Next packet that the host received from the tunnel.
    pub(crate) async fn delivered(&self) -> Vec<u8> {
        self.take(|state| state.to_host.pop_front()).await
    }

    /// Wait until the host's packets have been read.
    pub(crate) async fn drained(&self) {
        self.take(|state| state.from_host.is_empty().then_some(()))
            .await;
    }

    /// Fail every call from now on.
    pub(crate) fn fail(&self) {
        self.change(|state| state.failed = true);
    }

    fn change<T>(&self, change: impl FnOnce(&mut DeviceState) -> T) -> T {
        let result = change(&mut self.state.lock().expect("device"));
        self.changed.notify_waiters();
        result
    }

    async fn take<T>(&self, mut take: impl FnMut(&mut DeviceState) -> Option<T>) -> T {
        loop {
            let changed = self.changed.notified();
            if let Some(value) = take(&mut self.state.lock().expect("device")) {
                self.changed.notify_waiters();
                return value;
            }
            changed.await;
        }
    }
}

impl PacketDevice for MemoryDevice {
    async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let packet = self
            .take(|state| {
                if state.failed {
                    return Some(Err(io::ErrorKind::BrokenPipe.into()));
                }
                state.from_host.pop_front().map(io::Result::Ok)
            })
            .await?;
        buffer[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }

    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        self.change(|state| {
            if state.failed {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            state.to_host.push_back(packet.to_vec());
            Ok(packet.len())
        })
    }
}
