//! Moves packets between a circuit and the backend, and charges for each delivered packet.
//!
//! The backend stops being read while credit is missing, so a late voucher delays traffic and
//! does not end the session. Client packets that arrive without paid service time are dropped and
//! not charged, and a client may send only one credit window of them between two vouchers.

use std::{io, time::Duration};

use iroha_data_model::soranet::{
    vpn::{VPN_DEFAULT_TUNNEL_MTU_BYTES, VpnFlowLabelV1, VpnPaddedCellV1},
    vpn_packet::{VpnPacketFramingError, VpnPacketStreamDecoder},
};
use rand::RngExt as _;
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    time::timeout,
};

use super::{
    ledger::{Shortage, VoucherError},
    meter::Meter,
    stream::{ClientCell, ProtocolError, check_client_cell},
};
use crate::{
    vpn::{VpnFrameIoError, VpnPacer},
    vpn_adapter::{VpnAdapter, VpnBridge},
};

const TUNNEL_MTU: usize = VPN_DEFAULT_TUNNEL_MTU_BYTES as usize;
const BACKEND_READ_BYTES: usize = 16 * 1024;
/// Vouchers that a client may send at once, and per second. Each costs a signature check, and only
/// the newest matters, so more of them wait instead of ending the session.
const VOUCHER_BURST: u64 = 64;

/// Orderly end of a circuit. Only [`End::ClientClosed`] ends the session itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    ClientClosed,
    ClientGone,
    BackendClosed,
    CreditExhausted,
}

#[derive(Debug, Error)]
pub(super) enum BridgeError {
    #[error("the tunnel stream failed: {0}")]
    Tunnel(#[from] VpnFrameIoError),
    #[error("the backend stream failed: {0}")]
    Backend(#[source] io::Error),
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error(transparent)]
    Framing(#[from] VpnPacketFramingError),
    #[error("a usage voucher was refused: {0}")]
    Voucher(#[from] VoucherError),
}

/// Interval after which an idle tunnel carries a cover cell.
#[derive(Debug, Clone, Copy)]
pub(super) struct IdleCover {
    pub(super) interval: Duration,
    pub(super) max_jitter: Duration,
}

/// Client side of a circuit.
pub(super) struct ClientReader<R> {
    pub(super) stream: R,
    pub(super) adapter: VpnAdapter,
    pub(super) circuit_id: [u8; 16],
    pub(super) flow_label: VpnFlowLabelV1,
}

impl<R: AsyncRead + Unpin> ClientReader<R> {
    /// Read one cell and pass its meaning to `handle`. Returns `None` at the end of the stream.
    pub(super) async fn next<T>(
        &mut self,
        handle: impl FnOnce(ClientCell<'_>) -> T,
    ) -> Result<Option<T>, BridgeError> {
        let mut frame = VpnPaddedCellV1::zeroed();
        match self
            .adapter
            .read_bound_ingress_into(
                &mut self.stream,
                &mut frame,
                self.circuit_id,
                self.flow_label,
            )
            .await
        {
            Ok(cell) => Ok(Some(handle(ClientCell::parse(&cell)?))),
            Err(VpnFrameIoError::FrameLength { actual: 0, .. }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Wait for the voucher that pays for the start of the service.
    pub(super) async fn first_voucher(
        &mut self,
        meter: &Meter,
    ) -> Result<Option<End>, BridgeError> {
        let accepted = self
            .next(|cell| match cell {
                ClientCell::Voucher(voucher) => {
                    meter.accept(&voucher)?;
                    Ok(None)
                }
                ClientCell::Close => Ok(Some(End::ClientClosed)),
                ClientCell::Data(_) | ClientCell::Attach => Err(BridgeError::Protocol(
                    ProtocolError("service starts with a usage voucher"),
                )),
            })
            .await?;
        accepted.unwrap_or(Ok(Some(End::ClientGone)))
    }
}

/// Serve one circuit until either side ends it or the client stops paying.
///
/// `credit_wait` bounds how long missing credit may pause the session.
pub(super) async fn run<R, W, S>(
    client: &mut ClientReader<R>,
    writer: &mut W,
    cells: &mut VpnBridge,
    backend: S,
    meter: &Meter,
    credit_wait: Duration,
    idle_cover: Option<IdleCover>,
) -> Result<End, BridgeError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (backend_reader, backend_writer) = tokio::io::split(backend);
    tokio::select! {
        end = to_client(backend_reader, writer, cells, meter, credit_wait, idle_cover) => end,
        end = to_backend(client, backend_writer, meter) => end,
        () = meter.abandoned(credit_wait) => Ok(End::CreditExhausted),
    }
}

async fn to_client<B: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut backend: B,
    writer: &mut W,
    cells: &mut VpnBridge,
    meter: &Meter,
    credit_wait: Duration,
    idle_cover: Option<IdleCover>,
) -> Result<End, BridgeError> {
    let mut chunk = vec![0_u8; BACKEND_READ_BYTES];
    let mut packets = VpnPacketStreamDecoder::new(TUNNEL_MTU);
    loop {
        let read = loop {
            let Some(cover) = idle_cover else {
                break backend.read(&mut chunk).await;
            };
            let max_jitter = u64::try_from(cover.max_jitter.as_millis()).unwrap_or(u64::MAX);
            let jitter = Duration::from_millis(rand::rng().random_range(0..=max_jitter));
            match timeout(cover.interval + jitter, backend.read(&mut chunk)).await {
                Ok(read) => break read,
                Err(_) => cells.send_cover(writer).await?,
            }
        }
        .map_err(BridgeError::Backend)?;
        if read == 0 {
            return Ok(End::BackendClosed);
        }
        packets.push(&chunk[..read]);
        while let Some(packet) = packets.next_packet()? {
            let bytes = packet.billed_bytes();
            if !meter.wait_for_egress_credit(bytes, credit_wait).await {
                return Ok(End::CreditExhausted);
            }
            cells.send_buffer(writer, packet.framed()).await?;
            meter.ledger().record_egress(bytes);
        }
    }
}

async fn to_backend<R: AsyncRead + Unpin, B: AsyncWrite + Unpin>(
    client: &mut ClientReader<R>,
    mut backend: B,
    meter: &Meter,
) -> Result<End, BridgeError> {
    /// Work left after the borrowed cell was decoded.
    enum Next {
        Packets { cell_bytes: usize },
        Voucher(Box<iroha_data_model::soranet::vpn::VpnUsageVoucherEnvelopeV1>),
        Close,
    }
    let mut packets = VpnPacketStreamDecoder::new(TUNNEL_MTU);
    let mut vouchers = VpnPacer::new(VOUCHER_BURST, VOUCHER_BURST);
    let unpaid_limit = meter.ledger().credit_window_bytes();
    let mut unpaid_bytes = 0_u64;
    loop {
        let next = client
            .next(|cell| match cell {
                ClientCell::Data(payload) => {
                    packets.push(payload);
                    Ok(Next::Packets {
                        cell_bytes: payload.len(),
                    })
                }
                ClientCell::Voucher(voucher) => Ok(Next::Voucher(voucher)),
                ClientCell::Close => Ok(Next::Close),
                ClientCell::Attach => Err(ProtocolError("the circuit is already attached")),
            })
            .await?;
        match next.transpose()? {
            None => return Ok(End::ClientGone),
            Some(Next::Close) => return Ok(End::ClientClosed),
            Some(Next::Voucher(voucher)) => {
                vouchers.admit(1).await;
                meter.accept(&voucher)?;
                unpaid_bytes = 0;
            }
            Some(Next::Packets { cell_bytes }) => {
                let mut completed = false;
                while let Some(packet) = packets.next_packet()? {
                    completed = true;
                    let bytes = packet.billed_bytes();
                    match meter.ingress_shortage(bytes) {
                        None => {
                            backend
                                .write_all(packet.framed())
                                .await
                                .map_err(BridgeError::Backend)?;
                            meter.ledger().record_ingress(bytes);
                        }
                        // The client cannot know exactly when its paid time ends here.
                        Some(Shortage::Time) => {
                            unpaid_bytes = unpaid_bytes.saturating_add(bytes);
                            if unpaid_bytes > unpaid_limit {
                                return Err(ProtocolError(
                                    "too much traffic without paid service time",
                                )
                                .into());
                            }
                        }
                        Some(Shortage::Bytes) => {
                            return Err(
                                ProtocolError("traffic exceeds the client's own voucher").into()
                            );
                        }
                    }
                }
                check_client_cell(cell_bytes, completed)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use iroha_data_model::soranet::vpn::{VpnCellClassV1, VpnCellV1, VpnHelperTicketV1};
    use tokio::{io::DuplexStream, time::Instant};

    use super::{
        super::{
            ledger::{CreditLimits, UsageLedger},
            test_support::{
                METERING_SEED, client_cell, framed, now_ms, ticket, voucher_envelope,
                voucher_payload,
            },
        },
        *,
    };
    use crate::{
        config::VpnConfig,
        metrics::Metrics,
        vpn::{VpnOverlay, VpnSession},
    };

    const WINDOW_BYTES: u64 = 2_000;

    /// Client whose circuit has started. Everything is in memory.
    struct Fixture {
        ticket: VpnHelperTicketV1,
        meter: Meter,
        cells: DuplexStream,
        reader: ClientReader<DuplexStream>,
        sequence: u64,
    }

    impl Fixture {
        /// Start with a voucher for `active_ms` of service, and with ample byte credit.
        fn new(active_ms: u64) -> Self {
            let ticket = ticket(now_ms());
            let limits = CreditLimits {
                bytes: WINDOW_BYTES,
                active_ms: 15_000,
                clock_skew_ms: 5_000,
            };
            let meter = Meter::new(UsageLedger::new(Arc::new(ticket.clone()), limits));
            let (cells, stream) = tokio::io::duplex(1024 * 1024);
            let reader = ClientReader {
                stream,
                adapter: VpnAdapter::new(
                    VpnSession::from_parts(Arc::new(Metrics::new())),
                    VpnOverlay::from_config(VpnConfig::default()),
                ),
                circuit_id: ticket.session_id,
                flow_label: VpnFlowLabelV1::for_session(&ticket.session_id),
            };
            let fixture = Self {
                ticket,
                meter,
                cells,
                reader,
                sequence: 0,
            };
            fixture
                .meter
                .accept(&fixture.voucher(1, active_ms))
                .expect("first voucher");
            fixture
        }

        fn voucher(
            &self,
            sequence: u64,
            active_ms: u64,
        ) -> iroha_data_model::soranet::vpn::VpnUsageVoucherEnvelopeV1 {
            voucher_envelope(
                &self.ticket,
                METERING_SEED,
                sequence,
                100_000,
                100_000,
                active_ms,
            )
        }

        async fn send(&mut self, class: VpnCellClassV1, payload: &[u8]) {
            let cell = client_cell(&self.ticket, self.sequence, class, payload);
            self.sequence += 1;
            self.cells
                .write_all(VpnPaddedCellV1::as_ref(&cell))
                .await
                .expect("send cell");
        }

        async fn send_voucher(&mut self, sequence: u64, active_ms: u64) {
            let payload = voucher_payload(&self.voucher(sequence, active_ms));
            self.send(VpnCellClassV1::Control, &payload).await;
        }

        /// Let the relay handle what the client sent before it left. Returns the bytes that reached
        /// the backend as well.
        async fn finish(self) -> (Result<End, BridgeError>, Vec<u8>, Meter) {
            let Self {
                meter,
                cells,
                mut reader,
                ..
            } = self;
            drop(cells);
            let mut backend = Vec::new();
            let result = {
                let _running = meter.start();
                to_backend(&mut reader, &mut backend, &meter).await
            };
            (result, backend, meter)
        }
    }

    fn ingress(meter: &Meter) -> u64 {
        meter.ledger().usage(Instant::now()).ingress_bytes
    }

    #[tokio::test(start_paused = true)]
    async fn vouchers_beyond_the_burst_wait() {
        let mut client = Fixture::new(5_000);
        for sequence in 2..=1 + 3 * VOUCHER_BURST {
            client.send_voucher(sequence, 5_000).await;
        }
        let started = Instant::now();
        let (result, _, meter) = client.finish().await;
        assert_eq!(result.expect("every voucher is valid"), End::ClientGone);
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(2) && elapsed < Duration::from_millis(2_100),
            "{elapsed:?}"
        );
        let newest = meter.ledger().terms(Instant::now()).newest_voucher;
        assert_eq!(
            newest.expect("voucher").body.sequence,
            1 + 3 * VOUCHER_BURST
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_repeated_voucher_ends_the_circuit_before_later_traffic() {
        let mut client = Fixture::new(5_000);
        client.send_voucher(1, 5_000).await;
        client.send(VpnCellClassV1::Data, &framed(40)).await;
        let (result, backend, _) = client.finish().await;
        assert!(matches!(
            result,
            Err(BridgeError::Voucher(VoucherError::NotCumulative))
        ));
        assert!(backend.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn cells_that_cannot_be_billed_end_the_circuit() {
        use VpnCellClassV1::{Control, Cover, Data, KeepAlive};
        let partial = &framed(100)[..50];
        let cases: [(&str, VpnCellClassV1, &[u8]); 7] = [
            ("cover", Cover, &[]),
            ("keep-alive", KeepAlive, &[]),
            ("empty data", Data, &[]),
            ("one byte", Data, &[0]),
            ("partial packet", Data, partial),
            ("empty control", Control, &[]),
            ("unknown control", Control, b"keepalive"),
        ];
        for (name, class, payload) in cases {
            let mut client = Fixture::new(5_000);
            client.send(class, payload).await;
            client.send(Data, &framed(40)).await;
            let (result, backend, meter) = client.finish().await;
            assert!(matches!(result, Err(BridgeError::Protocol(_))), "{name}");
            assert!(backend.is_empty(), "{name}");
            assert_eq!(ingress(&meter), 0, "{name}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn packets_before_an_invalid_length_are_delivered_and_charged() {
        let mut client = Fixture::new(5_000);
        let mut cell = [framed(40), framed(60)].concat();
        cell.extend_from_slice(&u16::try_from(TUNNEL_MTU + 1).expect("length").to_be_bytes());
        client.send(VpnCellClassV1::Data, &cell).await;
        client.send(VpnCellClassV1::Data, &framed(80)).await;
        let (result, backend, meter) = client.finish().await;
        assert!(matches!(result, Err(BridgeError::Framing(_))));
        assert_eq!(backend, [framed(40), framed(60)].concat());
        assert_eq!(ingress(&meter), 100);
    }

    #[tokio::test(start_paused = true)]
    async fn a_packet_in_several_cells_is_charged_once_it_is_complete() {
        let mut client = Fixture::new(5_000);
        let packet = framed(TUNNEL_MTU);
        let (first, rest) = packet.split_at(VpnCellV1::max_payload_len());
        client.send(VpnCellClassV1::Data, first).await;
        client.send(VpnCellClassV1::Data, rest).await;
        client.send(VpnCellClassV1::Data, first).await;
        let (result, backend, meter) = client.finish().await;
        assert_eq!(result.expect("valid cells"), End::ClientGone);
        assert_eq!(backend, packet);
        assert_eq!(ingress(&meter), TUNNEL_MTU as u64);
    }

    /// A new voucher continues the service. Without one the client cannot keep the relay busy.
    #[tokio::test(start_paused = true)]
    async fn traffic_without_paid_time_is_free_but_limited_to_one_window() {
        const PACKET: usize = 500;
        let per_window = WINDOW_BYTES / PACKET as u64;
        // One millisecond of paid time is over when the relay reads the first packet.
        let run = async |packets: u64, voucher_after: Option<u64>| {
            let mut client = Fixture::new(1);
            for index in 0..packets {
                if voucher_after == Some(index) {
                    client.send_voucher(2, 1).await;
                }
                client.send(VpnCellClassV1::Data, &framed(PACKET)).await;
            }
            let running = client.meter.start();
            tokio::time::sleep(Duration::from_millis(1)).await;
            drop(running);
            client.finish().await
        };
        let (result, backend, meter) = run(per_window, None).await;
        assert_eq!(result.expect("within the window"), End::ClientGone);
        assert!(backend.is_empty());
        assert_eq!(ingress(&meter), 0);
        let (result, ..) = run(per_window + 1, None).await;
        assert!(matches!(result, Err(BridgeError::Protocol(_))));
        let (result, ..) = run(2 * per_window, Some(per_window)).await;
        assert_eq!(result.expect("a voucher opens a window"), End::ClientGone);
    }
}
