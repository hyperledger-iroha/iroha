//! One circuit of a session: cells to and from the relay, packets to and from the tunnel device.
//!
//! The client speaks first with an attach cell. The relay answers with its terms, the client pays
//! with a first voucher, and then both sides send packets. Only the upstream loop writes, and it
//! never abandons a cell that it has started, so a stopped session still ends with an intact close
//! cell.

use std::{
    convert::Infallible,
    future::Future,
    io,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use iroha_data_model::soranet::{
    vpn::{
        VPN_DEFAULT_TUNNEL_MTU_BYTES, VpnCellClassV1, VpnCellError, VpnCellFlagsV1,
        VpnCellHeaderV1, VpnCellV1, VpnCellViewV1, VpnFlowLabelV1, VpnPaddedCellV1,
    },
    vpn_packet::{
        VPN_PACKET_PREFIX_LEN, VpnClientAddressesV1, VpnPacketDirectionV1, VpnPacketFramingError,
        VpnPacketStreamDecoder, frame_vpn_packet, validate_vpn_packet_v1,
    },
    vpn_session::{
        VPN_SESSION_ATTACH_CONTROL_MAGIC, VPN_SESSION_CLOSE_CONTROL_MAGIC, VpnCircuitEndV1,
        VpnSessionTermsV1,
    },
};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    sync::{Notify, watch},
    time::{Instant, sleep_until, timeout},
};

use crate::payment::{Payer, PaymentError};

const TUNNEL_MTU: usize = VPN_DEFAULT_TUNNEL_MTU_BYTES as usize;
/// Wait for the terms. A relay may need 10 s to stop the previous circuit of the session.
const TERMS_LIMIT: Duration = Duration::from_secs(20);
/// Wait for a stream that is blocked while the session closes, and for the relay to confirm.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);
/// Wait for the reason of a relay that has ended the tunnel stream.
const REASON_LIMIT: Duration = Duration::from_secs(1);

/// Network interface that holds the client's tunnel addresses.
///
/// Dropping a pending call must not lose a packet that the call has not returned.
pub trait PacketDevice {
    /// Read one packet and return its length.
    fn recv(&self, packet: &mut [u8]) -> impl Future<Output = io::Result<usize>>;
    /// Write one packet and return the number of bytes that were taken.
    fn send(&self, packet: &[u8]) -> impl Future<Output = io::Result<usize>>;
}

/// Protected tunnel stream of one circuit.
pub struct CircuitIo<R, W, E> {
    /// Bytes from the relay.
    pub reader: R,
    /// Bytes to the relay. Data may stay buffered until the writer is flushed.
    pub writer: W,
    /// Ends when the relay has closed the circuit, with the reason if it belongs to this protocol.
    pub ended: E,
}

/// Identity of the cells of one session.
#[derive(Debug, Clone, Copy)]
pub struct CellIdentity {
    session_id: [u8; 16],
    flow_label: VpnFlowLabelV1,
    padding_budget_ms: u16,
}

impl CellIdentity {
    /// Derive the values that both sides expect in every cell of a session.
    #[must_use]
    pub fn new(session_id: [u8; 16], padding_budget_ms: u16) -> Self {
        Self {
            session_id,
            flow_label: VpnFlowLabelV1::for_session(&session_id),
            padding_budget_ms,
        }
    }

    /// Session whose cells these are.
    #[must_use]
    pub const fn session_id(&self) -> [u8; 16] {
        self.session_id
    }
}

/// What the session has done so far. The totals never decrease, in contrast to the paid usage,
/// which a new circuit takes over from the relay.
#[derive(Debug, Default)]
pub struct SessionStatus {
    connected: AtomicBool,
    sent: AtomicU64,
    received: AtomicU64,
}

impl SessionStatus {
    /// Whether a circuit carries packets now.
    #[must_use]
    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// Bytes of the packets sent to and received from the relay.
    #[must_use]
    pub fn traffic(&self) -> (u64, u64) {
        (
            self.sent.load(Ordering::Relaxed),
            self.received.load(Ordering::Relaxed),
        )
    }

    pub(crate) fn set_connected(&self, connected: bool) {
        self.connected.store(connected, Ordering::Relaxed);
    }
}

/// Reason for which a circuit ended before the session was over.
#[derive(Debug, Error)]
pub enum CircuitError {
    /// No circuit could be established.
    #[error("the relay could not be reached: {0}")]
    Connect(String),
    /// The relay ended the circuit.
    #[error("the relay ended the circuit: {}", .0.reason())]
    Ended(VpnCircuitEndV1),
    /// The relay did not answer in time.
    #[error("the relay sent no terms in time")]
    NoTerms,
    /// The tunnel stream failed.
    #[error("the tunnel stream failed: {0}")]
    Stream(#[source] io::Error),
    /// The relay sent something that the protocol does not allow.
    #[error("the relay broke the tunnel protocol: {0}")]
    Protocol(&'static str),
    /// The relay sent a malformed cell.
    #[error("the relay sent a malformed cell: {0}")]
    Cell(#[from] VpnCellError),
    /// The relay sent a malformed packet stream.
    #[error("the relay broke the packet stream: {0}")]
    Framing(#[from] VpnPacketFramingError),
    /// The client does not pay on the relay's terms.
    #[error(transparent)]
    Payment(#[from] PaymentError),
    /// The tunnel interface failed.
    #[error("the tunnel interface failed: {0}")]
    Device(#[source] io::Error),
}

impl CircuitError {
    /// Whether another circuit cannot succeed either.
    #[must_use]
    pub const fn is_final(&self) -> bool {
        match self {
            Self::Ended(end) => end.is_final(),
            Self::Payment(_) | Self::Device(_) => true,
            Self::Connect(_)
            | Self::NoTerms
            | Self::Stream(_)
            | Self::Protocol(_)
            | Self::Cell(_)
            | Self::Framing(_) => false,
        }
    }
}

/// Circuit that the relay has accepted and that the client has not paid for yet.
pub struct Circuit<R, W, E> {
    cells: CellWriter<W>,
    reader: CellReader<R>,
    ended: E,
}

impl<R, W, E> Circuit<R, W, E>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    E: Future<Output = Option<VpnCircuitEndV1>> + Unpin,
{
    /// Prove possession of the circuit keys and take the relay's terms into the account.
    ///
    /// # Errors
    /// Returns why the relay refused the circuit, or why the client refuses the terms.
    pub async fn attach(
        io: CircuitIo<R, W, E>,
        identity: CellIdentity,
        payer: &mut Payer,
        now_ms: impl Fn() -> u64,
    ) -> Result<Self, CircuitError> {
        let mut circuit = Self {
            cells: CellWriter {
                stream: io.writer,
                identity,
                sequence: 0,
            },
            reader: CellReader {
                stream: io.reader,
                identity,
            },
            ended: io.ended,
        };
        match circuit.receive_terms().await {
            Ok(terms) => {
                payer.attach(terms, Instant::now(), now_ms())?;
                Ok(circuit)
            }
            Err(error) => Err(circuit.explain(error).await),
        }
    }

    async fn receive_terms(&mut self) -> Result<VpnSessionTermsV1, CircuitError> {
        self.cells.control(VPN_SESSION_ATTACH_CONTROL_MAGIC).await?;
        timeout(TERMS_LIMIT, async {
            loop {
                let mut frame = VpnPaddedCellV1::zeroed();
                let cell = self.reader.next(&mut frame).await?;
                match cell.header.class {
                    VpnCellClassV1::Cover => {}
                    VpnCellClassV1::Control => {
                        return VpnSessionTermsV1::from_control_payload(cell.payload)
                            .map_err(|error| PaymentError::from(error).into());
                    }
                    _ => return Err(CircuitError::Protocol("the terms come first")),
                }
            }
        })
        .await
        .unwrap_or(Err(CircuitError::NoTerms))
    }

    /// Carry packets until the circuit fails or `stop` becomes true. A stopped session is closed
    /// for good: the relay settles it.
    ///
    /// # Errors
    /// Returns why the circuit ended although nobody stopped the session.
    pub async fn serve<D: PacketDevice>(
        mut self,
        payer: &mut Payer,
        device: &D,
        addresses: VpnClientAddressesV1,
        status: &SessionStatus,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(), CircuitError> {
        let account = Account {
            payer: Mutex::new(payer),
            credit_low: Notify::new(),
        };
        let stopped = stop.clone();
        let served = tokio::select! {
            sent = upstream(&mut self.cells, &account, device, addresses, status, stopped) => sent,
            received = downstream(&mut self.reader, &account, device, addresses, status) => {
                Err(received)
            }
            // The upstream loop also stops, unless the relay does not take its last cell.
            () = async {
                wait_until_stopped(stop).await;
                tokio::time::sleep(CLOSE_LIMIT).await;
            } => Ok(()),
        };
        match served {
            Ok(()) => {
                // The relay closes the circuit after it has read the close cell.
                let _ = timeout(CLOSE_LIMIT, async {
                    self.cells.stream.shutdown().await?;
                    let _ = (&mut self.ended).await;
                    io::Result::Ok(())
                })
                .await;
                Ok(())
            }
            Err(error) => Err(self.explain(error).await),
        }
    }

    /// Replace the effect that this side saw by the reason that the relay gave.
    async fn explain(mut self, error: CircuitError) -> CircuitError {
        if !matches!(error, CircuitError::Stream(_)) {
            return error;
        }
        match timeout(REASON_LIMIT, &mut self.ended).await {
            Ok(Some(end)) => CircuitError::Ended(end),
            Ok(None) | Err(_) => error,
        }
    }
}

/// Return when the session is stopped, or when nobody can stop it any more.
pub(crate) async fn wait_until_stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopped| *stopped).await;
}

/// The account that both directions share.
struct Account<'a> {
    payer: Mutex<&'a mut Payer>,
    /// The relay's packets have used so much credit that a new voucher is due.
    credit_low: Notify,
}

impl<'a> Account<'a> {
    fn payer(&self) -> MutexGuard<'_, &'a mut Payer> {
        self.payer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn upstream<W: AsyncWrite + Unpin, D: PacketDevice>(
    cells: &mut CellWriter<W>,
    account: &Account<'_>,
    device: &D,
    addresses: VpnClientAddressesV1,
    status: &SessionStatus,
    mut stop: watch::Receiver<bool>,
) -> Result<(), CircuitError> {
    enum Event {
        Packet(usize),
        Voucher,
        Stop,
    }
    // One byte more than fits, so that the framing refuses a longer packet instead of cutting it.
    let mut frame = vec![0_u8; VPN_PACKET_PREFIX_LEN + TUNNEL_MTU + 1];
    cells.pay(account).await?;
    status.set_connected(true);
    loop {
        let renewal = account.payer().renewal_due().unwrap_or_else(Instant::now);
        let event = tokio::select! {
            biased;
            () = wait_until_stopped(&mut stop) => Event::Stop,
            () = account.credit_low.notified() => Event::Voucher,
            () = sleep_until(renewal) => Event::Voucher,
            read = device.recv(&mut frame[VPN_PACKET_PREFIX_LEN..]) => {
                Event::Packet(read.map_err(CircuitError::Device)?)
            }
        };
        match event {
            Event::Stop => return cells.control(VPN_SESSION_CLOSE_CONTROL_MAGIC).await,
            Event::Voucher => cells.pay(account).await?,
            Event::Packet(length) => {
                // What the relay's exit would refuse must not be sent and paid for.
                let framed = &mut frame[..VPN_PACKET_PREFIX_LEN + length];
                let Ok(packet) = frame_vpn_packet(framed, TUNNEL_MTU) else {
                    continue;
                };
                let direction = VpnPacketDirectionV1::FromClient;
                if validate_vpn_packet_v1(packet.packet(), addresses, direction).is_err() {
                    continue;
                }
                let bytes = packet.billed_bytes();
                if account.payer().needs_voucher(bytes) {
                    cells.pay(account).await?;
                }
                account.payer().count_ingress(bytes);
                cells.data(packet.framed()).await?;
                status.sent.fetch_add(bytes, Ordering::Relaxed);
            }
        }
    }
}

async fn downstream<R: AsyncRead + Unpin, D: PacketDevice>(
    reader: &mut CellReader<R>,
    account: &Account<'_>,
    device: &D,
    addresses: VpnClientAddressesV1,
    status: &SessionStatus,
) -> CircuitError {
    match deliver(reader, account, device, addresses, status).await {
        Ok(never) => match never {},
        Err(error) => error,
    }
}

async fn deliver<R: AsyncRead + Unpin, D: PacketDevice>(
    reader: &mut CellReader<R>,
    account: &Account<'_>,
    device: &D,
    addresses: VpnClientAddressesV1,
    status: &SessionStatus,
) -> Result<Infallible, CircuitError> {
    let mut packets = VpnPacketStreamDecoder::new(TUNNEL_MTU);
    let mut frame = VpnPaddedCellV1::zeroed();
    loop {
        let cell = reader.next(&mut frame).await?;
        match cell.header.class {
            VpnCellClassV1::Data => packets.push(cell.payload),
            VpnCellClassV1::Cover => continue,
            _ => return Err(CircuitError::Protocol("unexpected control cell")),
        }
        while let Some(packet) = packets.next_packet()? {
            // The relay bills what it sends, whether or not this host accepts it.
            let bytes = packet.billed_bytes();
            if account.payer().count_egress(bytes) {
                account.credit_low.notify_one();
            }
            status.received.fetch_add(bytes, Ordering::Relaxed);
            let packet = packet.packet();
            if validate_vpn_packet_v1(packet, addresses, VpnPacketDirectionV1::ToClient).is_ok() {
                let written = device.send(packet).await.map_err(CircuitError::Device)?;
                if written != packet.len() {
                    return Err(CircuitError::Device(io::ErrorKind::WriteZero.into()));
                }
            }
        }
    }
}

struct CellWriter<W> {
    stream: W,
    identity: CellIdentity,
    sequence: u64,
}

impl<W: AsyncWrite + Unpin> CellWriter<W> {
    async fn pay(&mut self, account: &Account<'_>) -> Result<(), CircuitError> {
        let voucher = account.payer().next_voucher(Instant::now())?;
        self.control(&voucher).await
    }

    async fn control(&mut self, payload: &[u8]) -> Result<(), CircuitError> {
        self.cell(VpnCellClassV1::Control, payload).await?;
        self.stream.flush().await.map_err(CircuitError::Stream)
    }

    async fn data(&mut self, framed_packet: &[u8]) -> Result<(), CircuitError> {
        for chunk in framed_packet.chunks(VpnCellV1::max_payload_len()) {
            self.cell(VpnCellClassV1::Data, chunk).await?;
        }
        self.stream.flush().await.map_err(CircuitError::Stream)
    }

    async fn cell(&mut self, class: VpnCellClassV1, payload: &[u8]) -> Result<(), CircuitError> {
        let cell = VpnCellV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class,
                flags: VpnCellFlagsV1::new(false, false, false, false),
                circuit_id: self.identity.session_id,
                flow_label: self.identity.flow_label,
                sequence: self.sequence,
                ack: 0,
                padding_budget_ms: self.identity.padding_budget_ms,
                payload_len: 0,
            },
            payload: payload.to_vec(),
        };
        let frame = cell.into_padded_frame()?;
        self.sequence = self.sequence.wrapping_add(1);
        self.stream
            .write_all(frame.as_ref())
            .await
            .map_err(CircuitError::Stream)
    }
}

struct CellReader<R> {
    stream: R,
    identity: CellIdentity,
}

impl<R: AsyncRead + Unpin> CellReader<R> {
    async fn next<'a>(
        &mut self,
        frame: &'a mut VpnPaddedCellV1,
    ) -> Result<VpnCellViewV1<'a>, CircuitError> {
        self.stream
            .read_exact(frame.as_mut())
            .await
            .map_err(CircuitError::Stream)?;
        // The cell borrows the caller's frame, not this function's reference to it.
        let frame: &'a VpnPaddedCellV1 = frame;
        let cell = VpnCellViewV1::parse(frame.as_ref(), VpnFlowLabelV1::MAX_BITS)?;
        if cell.header.circuit_id != self.identity.session_id
            || cell.header.flow_label != self.identity.flow_label
        {
            return Err(CircuitError::Protocol("the cell belongs to another tunnel"));
        }
        Ok(cell)
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::soranet::vpn::VPN_USAGE_VOUCHER_CONTROL_MAGIC;

    use super::*;
    use crate::test_support::{
        MemoryDevice, OPENED_MS, RelayEnded, RelayReader, RelaySide, RelayWriter, TestCircuit,
        addresses, circuit, identity, ipv4_packet, payer, terms,
    };

    fn attach(
        client: TestCircuit,
        payer: &mut Payer,
    ) -> impl Future<Output = Result<Circuit<RelayReader, RelayWriter, RelayEnded>, CircuitError>>
    {
        Circuit::attach(client, identity(), payer, || OPENED_MS)
    }

    /// Run a client circuit against a scripted relay.
    async fn run<T>(
        device: &MemoryDevice,
        status: &SessionStatus,
        relay: impl AsyncFnOnce(RelaySide, watch::Sender<bool>) -> T,
    ) -> (Result<(), CircuitError>, T) {
        let (client, relay_side) = circuit();
        let (stop, mut stopped) = watch::channel(false);
        let mut payer = payer(OPENED_MS);
        let client = async {
            let circuit = attach(client, &mut payer).await?;
            circuit
                .serve(&mut payer, device, addresses(), status, &mut stopped)
                .await
        };
        // A script that ends must not stop the session, so one sender outlives it.
        tokio::join!(client, relay(relay_side, stop.clone()))
    }

    #[tokio::test]
    async fn packets_follow_the_first_voucher_and_foreign_ones_are_dropped() {
        let device = MemoryDevice::default();
        let status = SessionStatus::default();
        let own = addresses().ipv4;
        let site = [203, 0, 114, 9].into();
        let large = ipv4_packet(own, site, 1_280);
        let small = ipv4_packet(own, site, 60);
        device.offer(&ipv4_packet([10, 208, 0, 99].into(), site, 60));
        device.offer(&ipv4_packet(own, [192, 168, 1, 1].into(), 60));
        device.offer(&large);
        device.offer(&small);
        let answer = ipv4_packet(site, own, 1_280);
        let foreign = ipv4_packet(site, [10, 208, 0, 99].into(), 100);

        let (result, ()) = run(&device, &status, async |mut relay, stop| {
            relay.expect_attach_and_send(&terms()).await;
            let voucher = relay.expect_voucher().await;
            assert_eq!(voucher.voucher.body.sequence, 0);
            assert_eq!(relay.receive_packet().await, large);
            assert_eq!(relay.receive_packet().await, small);
            relay.send_cover().await;
            relay.send_packet(&foreign).await;
            relay.send_packet(&answer).await;
            assert_eq!(device.delivered().await, answer);
            assert!(status.connected());
            stop.send_replace(true);
            relay.expect_close_and_confirm().await;
        })
        .await;
        result.expect("a stopped session is no failure");
        assert_eq!(
            status.traffic(),
            (1_340, 1_380),
            "the relay bills dropped packets"
        );
    }

    #[tokio::test]
    async fn received_bytes_renew_the_credit() {
        let device = MemoryDevice::default();
        let status = SessionStatus::default();
        let answer = ipv4_packet([203, 0, 114, 9].into(), addresses().ipv4, 1_000);
        let (result, ()) = run(&device, &status, async |mut relay, stop| {
            let window = terms().credit_bytes;
            relay.expect_attach_and_send(&terms()).await;
            let mut paid = relay.expect_voucher().await.voucher.body.egress_bytes;
            assert_eq!(paid, window);
            // Several windows pass although every packet waits for its credit.
            let mut used = 0;
            while used < 4 * window {
                while used + 1_000 > paid {
                    paid = relay.expect_voucher().await.voucher.body.egress_bytes;
                    assert!(paid <= used + window, "at most one window is prepaid");
                }
                relay.send_packet(&answer).await;
                used += 1_000;
                assert_eq!(device.delivered().await, answer);
            }
            stop.send_replace(true);
            relay.expect_close_and_confirm().await;
        })
        .await;
        result.expect("a stopped session is no failure");
    }

    #[tokio::test(start_paused = true)]
    async fn service_time_is_renewed_without_traffic() {
        let device = MemoryDevice::default();
        let status = SessionStatus::default();
        let (result, ()) = run(&device, &status, async |mut relay, stop| {
            relay.expect_attach_and_send(&terms()).await;
            let started = Instant::now();
            for renewal in 0..10_u64 {
                let voucher = relay.expect_voucher().await.voucher.body;
                let served = started.elapsed().as_millis() as u64;
                assert_eq!(served / 100, renewal * terms().credit_active_ms / 3 / 100);
                assert_eq!(voucher.active_ms, served + terms().credit_active_ms);
                assert_eq!(voucher.issued_at_ms, OPENED_MS + served);
            }
            stop.send_replace(true);
            relay.expect_close_and_confirm().await;
        })
        .await;
        result.expect("a stopped session is no failure");
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_waits_only_a_limited_time_for_a_relay_that_reads_nothing() {
        let device = MemoryDevice::default();
        let status = SessionStatus::default();
        let packet = ipv4_packet(addresses().ipv4, [203, 0, 114, 9].into(), 1_280);
        for _ in 0..1_000 {
            device.offer(&packet);
        }
        let started = Instant::now();
        let (result, _relay) = run(&device, &status, async |mut relay, stop| {
            relay.expect_attach_and_send(&terms()).await;
            relay.expect_voucher().await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            stop.send_replace(true);
            relay
        })
        .await;
        result.expect("a stopped session is no failure");
        assert!(started.elapsed() <= Duration::from_secs(1) + 2 * CLOSE_LIMIT);
    }

    #[tokio::test]
    async fn the_reason_of_the_relay_replaces_the_broken_stream() {
        let device = MemoryDevice::default();
        let status = SessionStatus::default();
        let (result, ()) = run(&device, &status, async |mut relay, _stop| {
            relay.expect_attach_and_send(&terms()).await;
            relay.expect_voucher().await;
            relay.end(Some(VpnCircuitEndV1::BackendUnavailable));
        })
        .await;
        let error = result.expect_err("the relay ended the circuit");
        assert!(matches!(
            error,
            CircuitError::Ended(VpnCircuitEndV1::BackendUnavailable)
        ));
        assert!(!error.is_final());

        let (client, mut relay) = circuit();
        let mut payer = payer(OPENED_MS);
        let (result, ()) = tokio::join!(attach(client, &mut payer), async {
            relay.expect_attach().await;
            relay.end(Some(VpnCircuitEndV1::TicketRefused));
        });
        let error = result.err().expect("the relay refused the ticket");
        assert!(matches!(
            error,
            CircuitError::Ended(VpnCircuitEndV1::TicketRefused)
        ));
        assert!(error.is_final());
    }

    #[tokio::test(start_paused = true)]
    async fn a_relay_without_terms_ends_the_attempt() {
        let (client, mut relay) = circuit();
        let mut payer = payer(OPENED_MS);
        let (result, _relay) = tokio::join!(attach(client, &mut payer), async {
            relay.expect_attach().await;
            relay
        });
        assert!(matches!(result.err(), Some(CircuitError::NoTerms)));
        assert!(payer.next_voucher(Instant::now()).is_err());
    }

    #[tokio::test]
    async fn cells_outside_the_protocol_end_the_circuit() {
        let device = MemoryDevice::default();
        let status = SessionStatus::default();
        let another = CellIdentity::new([9; 16], 10);
        for (identity, class, payload) in [
            (another, VpnCellClassV1::Data, &b"\0\x14"[..]),
            (identity(), VpnCellClassV1::Control, b"unexpected"),
            (
                identity(),
                VpnCellClassV1::Control,
                VPN_USAGE_VOUCHER_CONTROL_MAGIC,
            ),
            (identity(), VpnCellClassV1::KeepAlive, b""),
            // A packet of 19 bytes has no complete IP header.
            (identity(), VpnCellClassV1::Data, b"\0\x13"),
        ] {
            let (result, _relay) = run(&device, &status, async |mut relay, _stop| {
                relay.expect_attach_and_send(&terms()).await;
                relay.expect_voucher().await;
                relay.send_cell(identity, class, payload).await;
                relay
            })
            .await;
            let error = result.expect_err("the cell is outside the protocol");
            assert!(
                matches!(error, CircuitError::Protocol(_) | CircuitError::Framing(_)),
                "{error}"
            );
        }
    }

    #[tokio::test]
    async fn a_failing_interface_is_final() {
        let device = MemoryDevice::default();
        device.fail();
        let status = SessionStatus::default();
        let (result, _relay) = run(&device, &status, async |mut relay, _stop| {
            relay.expect_attach_and_send(&terms()).await;
            relay.expect_voucher().await;
            relay
        })
        .await;
        let error = result.expect_err("the interface failed");
        assert!(matches!(error, CircuitError::Device(_)) && error.is_final());
    }
}
