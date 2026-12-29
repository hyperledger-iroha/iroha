//! Route records on the member's exit stream, one at a time in each direction.
//!
//! Every method can be dropped at any await and called again: progress inside a record lives in
//! the reader or writer, not in the future.
use iroha_data_model::soranet::kaigi_route::{
    KAIGI_ROUTE_RECORD_HEADER_BYTES_V1, KaigiRouteCloseV1, KaigiRouteRecordKindV1 as Kind,
};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// One complete record as the hub's WebSocket frames it: the kind byte, then the body.
pub(super) struct Record {
    pub(super) kind: Kind,
    pub(super) message: Vec<u8>,
}
impl Record {
    pub(super) fn new(kind: Kind, body: &[u8]) -> Self {
        let mut message = Vec::with_capacity(1 + body.len());
        message.push(kind as u8);
        message.extend_from_slice(body);
        Self { kind, message }
    }
    pub(super) fn body(&self) -> &[u8] {
        &self.message[1..]
    }
}

/// Reads the member's records. Until the credential has been read it admits nothing longer.
pub(super) struct MemberReader<'a, R> {
    stream: &'a mut R,
    opened: bool,
    header: [u8; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1],
    kind: Kind,
    /// Empty while the header is incomplete.
    message: Vec<u8>,
    filled: usize,
}
impl<'a, R: AsyncRead + Unpin> MemberReader<'a, R> {
    pub(super) fn new(stream: &'a mut R) -> Self {
        Self {
            stream,
            opened: false,
            header: [0; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1],
            kind: Kind::Open,
            message: Vec::new(),
            filled: 0,
        }
    }

    fn admits(&self, kind: Kind) -> bool {
        match kind {
            Kind::Open => true,
            Kind::Frame | Kind::Revocation | Kind::Close => self.opened,
            Kind::Accepted | Kind::HubNonce | Kind::HubOpen | Kind::HubClose => false,
        }
    }

    /// Next record, or nothing when the member finished its stream between two records.
    ///
    /// The kind and length are checked before the body is allocated. A record that breaks the
    /// framing is an [`io::ErrorKind::InvalidData`] error.
    pub(super) async fn next(&mut self) -> io::Result<Option<Record>> {
        while self.message.is_empty() {
            let read = self.stream.read(&mut self.header[self.filled..]).await?;
            if read == 0 {
                return if self.filled == 0 {
                    Ok(None)
                } else {
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
            }
            self.filled += read;
            if self.filled == self.header.len() {
                let (kind, length) =
                    Kind::parse_header(self.header).map_err(|_| io::ErrorKind::InvalidData)?;
                if !self.admits(kind) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.kind = kind;
                self.message = vec![0; 1 + length];
                self.message[0] = kind as u8;
                self.filled = 1;
            }
        }
        while self.filled < self.message.len() {
            let read = self.stream.read(&mut self.message[self.filled..]).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.filled += read;
        }
        self.filled = 0;
        self.opened = true;
        Ok(Some(Record {
            kind: self.kind,
            message: std::mem::take(&mut self.message),
        }))
    }
}

/// Writes records to the member. It holds at most one.
pub(super) struct MemberWriter<'a, W> {
    stream: &'a mut W,
    record: Vec<u8>,
    written: usize,
}
impl<'a, W: AsyncWrite + Unpin> MemberWriter<'a, W> {
    pub(super) fn new(stream: &'a mut W) -> Self {
        Self {
            stream,
            record: Vec::new(),
            written: 0,
        }
    }

    /// Whether a queued record is not written yet.
    pub(super) fn busy(&self) -> bool {
        !self.record.is_empty()
    }

    /// Queue one record for [`Self::drain`]. The previous one must have been written.
    pub(super) fn queue(&mut self, kind: Kind, body: &[u8]) -> io::Result<()> {
        debug_assert!(!self.busy(), "the writer holds one record");
        let header = kind
            .header(body.len())
            .map_err(|_| io::ErrorKind::InvalidData)?;
        self.record.extend_from_slice(&header);
        self.record.extend_from_slice(body);
        Ok(())
    }

    /// Write the queued record.
    pub(super) async fn drain(&mut self) -> io::Result<()> {
        while self.written < self.record.len() {
            let written = self.stream.write(&self.record[self.written..]).await?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            self.written += written;
        }
        self.stream.flush().await?;
        self.record.clear();
        self.written = 0;
        Ok(())
    }

    /// Finish the queued record, say why the route ends, and finish the stream.
    pub(super) async fn close(self, code: KaigiRouteCloseV1) -> io::Result<()> {
        self.finish(Kind::Close, &[code as u8]).await
    }

    /// Forward the final record once, without appending an unsigned reason.
    pub(super) async fn finish(mut self, kind: Kind, body: &[u8]) -> io::Result<()> {
        self.drain().await?;
        self.queue(kind, body)?;
        self.drain().await?;
        self.stream.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_FRAME_MAX_BYTES_V1;
    use std::{future::Future as _, pin::pin, task::Poll};

    fn wire(kind: Kind, body: &[u8]) -> Vec<u8> {
        let mut bytes = kind.header(body.len()).expect("record header").to_vec();
        bytes.extend_from_slice(body);
        bytes
    }

    #[tokio::test]
    async fn records_survive_dropped_reads_at_every_byte() {
        let mut bytes = wire(Kind::Open, b"credential");
        bytes.extend(wire(Kind::Frame, b"first"));
        bytes.extend(wire(Kind::Close, &[0]));
        let (mut member, mut relay) = tokio::io::duplex(bytes.len());
        let mut reader = MemberReader::new(&mut relay);
        let mut records = Vec::new();
        for byte in bytes {
            member.write_all(&[byte]).await.expect("write one byte");
            // Poll once and drop the future, as `select!` does when another branch wins.
            let polled = {
                let mut next = pin!(reader.next());
                std::future::poll_fn(|context| Poll::Ready(next.as_mut().poll(context))).await
            };
            if let Poll::Ready(record) = polled {
                records.push(record.expect("valid record").expect("a record"));
            }
        }
        let read: Vec<_> = records
            .iter()
            .map(|record| (record.kind, record.body()))
            .collect();
        assert_eq!(
            read,
            [
                (Kind::Open, &b"credential"[..]),
                (Kind::Frame, b"first"),
                (Kind::Close, &[0]),
            ]
        );
        assert_eq!(
            records[1].message,
            Record::new(Kind::Frame, b"first").message
        );
        drop(member);
        assert!(reader.next().await.expect("clean end").is_none());
    }

    #[tokio::test]
    async fn only_a_credential_opens_and_only_member_kinds_follow() {
        for (opened, kind, admitted) in [
            (false, Kind::Open, true),
            (false, Kind::Frame, false),
            (false, Kind::Revocation, false),
            (false, Kind::Close, false),
            (true, Kind::Open, true),
            (true, Kind::Frame, true),
            (true, Kind::Revocation, true),
            (true, Kind::Close, true),
            (true, Kind::HubClose, false),
            (false, Kind::HubClose, false),
            (true, Kind::Accepted, false),
            (true, Kind::HubNonce, false),
            (true, Kind::HubOpen, false),
        ] {
            let body = [7; 32];
            let bytes = wire(kind, &body[..kind.max_body_bytes().min(32)]);
            let mut stream = bytes.as_slice();
            let mut reader = MemberReader::new(&mut stream);
            reader.opened = opened;
            let result = reader.next().await;
            assert_eq!(result.is_ok(), admitted, "{kind:?} opened={opened}");
            if let Err(error) = result {
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                assert!(reader.message.is_empty(), "a refused body is not allocated");
            }
        }
    }

    #[tokio::test]
    async fn malformed_and_truncated_records_are_refused() {
        let oversized = u32::try_from(KAIGI_ROUTE_FRAME_MAX_BYTES_V1 + 1).expect("fits");
        let mut long = vec![Kind::Frame as u8];
        long.extend_from_slice(&oversized.to_be_bytes());
        for (bytes, kind) in [
            (vec![9, 0, 0, 0, 1, 0], io::ErrorKind::InvalidData),
            (vec![0, 0, 0, 0, 0], io::ErrorKind::InvalidData),
            (long, io::ErrorKind::InvalidData),
            (vec![0, 0], io::ErrorKind::UnexpectedEof),
            (vec![0, 0, 0, 0, 2, 5], io::ErrorKind::UnexpectedEof),
        ] {
            let mut stream = bytes.as_slice();
            let mut reader = MemberReader::new(&mut stream);
            reader.opened = true;
            let Err(error) = reader.next().await else {
                panic!("{bytes:?} must be refused");
            };
            assert_eq!(error.kind(), kind, "{bytes:?}");
        }
    }

    #[tokio::test]
    async fn a_writer_resumes_after_dropped_writes_and_closes_in_order() {
        let (mut relay, mut member) = tokio::io::duplex(3);
        let mut writer = MemberWriter::new(&mut relay);
        assert!(!writer.busy());
        assert!(writer.queue(Kind::Frame, &[]).is_err());
        writer.queue(Kind::Frame, b"payload").expect("queue");
        assert!(writer.busy());
        let mut received = Vec::new();
        loop {
            let polled = {
                let mut drain = pin!(writer.drain());
                std::future::poll_fn(|context| Poll::Ready(drain.as_mut().poll(context))).await
            };
            if let Poll::Ready(result) = polled {
                result.expect("write record");
                break;
            }
            let mut byte = [0];
            member.read_exact(&mut byte).await.expect("make room");
            received.extend(byte);
        }
        assert!(!writer.busy());
        let (closed, rest) = tokio::join!(writer.close(KaigiRouteCloseV1::Budget), async {
            let mut rest = Vec::new();
            member.read_to_end(&mut rest).await.map(|_| rest)
        });
        closed.expect("close");
        received.extend(rest.expect("read to the end"));
        let mut expected = wire(Kind::Frame, b"payload");
        expected.extend(wire(Kind::Close, &[KaigiRouteCloseV1::Budget as u8]));
        assert_eq!(received, expected);
    }
}
