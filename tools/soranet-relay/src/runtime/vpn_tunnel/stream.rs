//! Protected tunnel stream of one circuit, and the packets inside its cells.

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use iroha_crypto::soranet::record::RecordLayer;
use iroha_data_model::soranet::{
    vpn::{
        VPN_USAGE_VOUCHER_CONTROL_MAGIC, VpnCellClassV1, VpnCellV1, VpnCellViewV1,
        VpnUsageVoucherEnvelopeV1,
    },
    vpn_session::{VPN_SESSION_ATTACH_CONTROL_MAGIC, VPN_SESSION_CLOSE_CONTROL_MAGIC},
};
use norito::codec::Decode as _;
use quinn::{Connection, RecvStream, SendStream};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, DuplexStream, ReadBuf, ReadHalf, WriteHalf},
    time::timeout,
};

use super::super::{
    connection_failure, record_stream_context,
    soranet_record_io::{RecordReader, RecordWriter},
    wait_for_finished_quic_send_stream,
};

/// Transport on which a circuit carries its tunnel stream.
pub(in crate::runtime) enum VpnTunnelIo {
    /// The client opens one bidirectional QUIC stream.
    Ordinary {
        connection: Connection,
        record_layer: Arc<RecordLayer>,
    },
    /// A lane of the strict transport, which already protects and paces its bytes.
    Strict(DuplexStream),
}

/// Failure to open the tunnel stream.
#[derive(Debug, Error)]
pub(super) enum OpenStreamError {
    #[error("the client opened no tunnel stream: {}", connection_failure(.0))]
    Accept(#[from] quinn::ConnectionError),
    #[error("the tunnel stream keys could not be derived: {0}")]
    Keys(String),
}

impl VpnTunnelIo {
    pub(super) async fn open(self) -> Result<(TunnelWriter, TunnelReader), OpenStreamError> {
        match self {
            Self::Ordinary {
                connection,
                record_layer,
            } => {
                let (send, recv) = connection.accept_bi().await?;
                let keys = record_layer
                    .stream(record_stream_context(send.id()))
                    .map_err(|error| OpenStreamError::Keys(error.to_string()))?;
                Ok((
                    TunnelWriter::Quic(RecordWriter::new(send, keys.sealer)),
                    TunnelReader::Quic(RecordReader::new(recv, keys.opener)),
                ))
            }
            Self::Strict(lane) => {
                let (reader, writer) = tokio::io::split(lane);
                Ok((TunnelWriter::Strict(writer), TunnelReader::Strict(reader)))
            }
        }
    }
}

pub(super) enum TunnelWriter {
    Quic(RecordWriter<SendStream>),
    Strict(WriteHalf<DuplexStream>),
}

impl TunnelWriter {
    /// Send FIN, and on QUIC wait until the client has received everything before it.
    pub(super) async fn finish(mut self, limit: Duration) {
        let _ = timeout(limit, async {
            self.shutdown().await?;
            if let Self::Quic(writer) = &self {
                let _ = wait_for_finished_quic_send_stream(writer.get_ref()).await;
            }
            io::Result::Ok(())
        })
        .await;
    }
}

impl AsyncWrite for TunnelWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Quic(writer) => Pin::new(writer).poll_write(context, buffer),
            Self::Strict(writer) => Pin::new(writer).poll_write(context, buffer),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(writer) => Pin::new(writer).poll_flush(context),
            Self::Strict(writer) => Pin::new(writer).poll_flush(context),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(writer) => Pin::new(writer).poll_shutdown(context),
            Self::Strict(writer) => Pin::new(writer).poll_shutdown(context),
        }
    }
}

pub(super) enum TunnelReader {
    Quic(RecordReader<RecvStream>),
    Strict(ReadHalf<DuplexStream>),
}

impl AsyncRead for TunnelReader {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(reader) => Pin::new(reader).poll_read(context, buffer),
            Self::Strict(reader) => Pin::new(reader).poll_read(context, buffer),
        }
    }
}

/// Violation of the tunnel protocol by the client or the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("VPN tunnel protocol violation: {0}")]
pub(super) struct ProtocolError(pub(super) &'static str);

/// Meaning of a cell that the client sent.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ClientCell<'a> {
    /// Next bytes of the packet stream.
    Data(&'a [u8]),
    /// First cell of a circuit.
    Attach,
    /// Newer prepaid usage voucher.
    Voucher(Box<VpnUsageVoucherEnvelopeV1>),
    /// The client ends its session for good.
    Close,
}

impl<'a> ClientCell<'a> {
    pub(super) fn parse(cell: &VpnCellViewV1<'a>) -> Result<Self, ProtocolError> {
        match cell.header.class {
            VpnCellClassV1::Data => Ok(Self::Data(cell.payload)),
            VpnCellClassV1::Control => Self::parse_control(cell.payload),
            // Neither carries paid traffic, so accepting them would be free work for the relay.
            VpnCellClassV1::Cover => Err(ProtocolError("clients must not send cover cells")),
            VpnCellClassV1::KeepAlive => {
                Err(ProtocolError("clients must not send keep-alive cells"))
            }
        }
    }

    fn parse_control(payload: &[u8]) -> Result<Self, ProtocolError> {
        if payload == VPN_SESSION_ATTACH_CONTROL_MAGIC {
            return Ok(Self::Attach);
        }
        if payload == VPN_SESSION_CLOSE_CONTROL_MAGIC {
            return Ok(Self::Close);
        }
        let mut body = payload
            .strip_prefix(VPN_USAGE_VOUCHER_CONTROL_MAGIC.as_slice())
            .ok_or(ProtocolError("unknown control cell"))?;
        let envelope = VpnUsageVoucherEnvelopeV1::decode(&mut body)
            .map_err(|_| ProtocolError("malformed usage voucher"))?;
        if !body.is_empty() {
            return Err(ProtocolError("usage voucher has trailing bytes"));
        }
        Ok(Self::Voucher(Box::new(envelope)))
    }
}

/// Check a data cell after its packets were taken out. A client may leave a packet incomplete only
/// in a full cell. Otherwise it could keep the relay busy with cells that never become billable.
pub(super) fn check_client_cell(
    payload_len: usize,
    completed_packet: bool,
) -> Result<(), ProtocolError> {
    if completed_packet || payload_len == VpnCellV1::max_payload_len() {
        Ok(())
    } else {
        Err(ProtocolError("a partial packet must fill its cell"))
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::soranet::vpn::{VpnCellFlagsV1, VpnCellHeaderV1, VpnFlowLabelV1};

    use super::*;

    #[test]
    fn only_full_cells_may_leave_a_packet_incomplete() {
        let full = VpnCellV1::max_payload_len();
        assert!(check_client_cell(full, false).is_ok());
        assert!(check_client_cell(full - 1, false).is_err());
        assert!(check_client_cell(0, false).is_err());
        assert!(check_client_cell(22, true).is_ok());
    }

    fn cell(class: VpnCellClassV1, payload: &[u8]) -> VpnCellViewV1<'_> {
        VpnCellViewV1 {
            header: VpnCellHeaderV1 {
                version: 1,
                class,
                flags: VpnCellFlagsV1::new(class == VpnCellClassV1::Cover, false, false, false),
                circuit_id: [1; 16],
                flow_label: VpnFlowLabelV1::for_session(&[1; 16]),
                sequence: 0,
                ack: 0,
                padding_budget_ms: 1,
                payload_len: u16::try_from(payload.len()).expect("length"),
            },
            payload,
        }
    }

    #[test]
    fn client_cells_have_exactly_the_documented_meanings() {
        use VpnCellClassV1::{Control, Cover, Data, KeepAlive};
        assert_eq!(
            ClientCell::parse(&cell(Data, b"bytes")),
            Ok(ClientCell::Data(b"bytes"))
        );
        assert_eq!(
            ClientCell::parse(&cell(Control, VPN_SESSION_ATTACH_CONTROL_MAGIC)),
            Ok(ClientCell::Attach)
        );
        assert_eq!(
            ClientCell::parse(&cell(Control, VPN_SESSION_CLOSE_CONTROL_MAGIC)),
            Ok(ClientCell::Close)
        );
        for refused in [
            cell(Cover, b""),
            cell(KeepAlive, b""),
            cell(Control, b""),
            cell(Control, b"SVPNAT1\0extra"),
            cell(Control, VPN_USAGE_VOUCHER_CONTROL_MAGIC),
        ] {
            assert!(ClientCell::parse(&refused).is_err());
        }
    }
}
