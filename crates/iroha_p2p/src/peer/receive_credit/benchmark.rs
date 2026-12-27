//! Non-shipping fixtures for the production record writer and credit-release path.

use super::{super::*, Writing};
use iroha_crypto::{Algorithm, KeyPair, encryption::ChaCha20Poly1305};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Wake, Waker},
};
use tokio::sync::futures::Notified;

const BINDING: [u8; 32] = [7; 32];

/// A fixed plaintext and authenticated record header, prepared outside timing.
pub struct RecordFixture {
    crypto: cryptographer::Cryptographer<ChaCha20Poly1305>,
    layout: ncore::FixedFrameLayout<Header>,
    header: Header,
    plaintext: Vec<u8>,
}

impl RecordFixture {
    /// Prepare a nonempty Data record of the requested plaintext length.
    pub fn new(bytes: usize) -> Self {
        Self {
            layout: Header::layout().expect("benchmark record layout"),
            crypto: cryptographer::Cryptographer::new(&iroha_crypto::SessionKey::new(vec![19; 32]))
                .expect("benchmark cipher"),
            header: Header::request(BINDING, Class::Lane, 1, bytes)
                .expect("nonempty benchmark record")
                .with_kind(Kind::Data),
            plaintext: vec![0xA5; bytes],
        }
    }

    /// Measure sealing a pre-encoded body, including one copy into the record.
    pub fn seal(&self) -> Vec<u8> {
        record::seal_record(&self.crypto, &self.header, &self.plaintext)
            .expect("seal benchmark record")
    }

    /// Seal, parse and authenticate a Request, returning its declared Data size.
    pub fn request_roundtrip(&self) -> u64 {
        let request = self.header.with_kind(Kind::Request);
        let mut wire = Writing::controls(&self.crypto, &self.layout, &[request], Vec::new())
            .expect("seal benchmark request")
            .record;
        let len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        let (encoded, body) = wire[4..].split_at_mut(len);
        let header =
            Header::decode_with_layout(&self.layout, encoded).expect("decode benchmark request");
        header.check(&BINDING).expect("check benchmark request");
        assert!(
            record::open(&self.crypto, encoded, body)
                .expect("authenticate benchmark request")
                .is_empty()
        );
        assert_eq!(header.kind().unwrap(), Kind::Request);
        header.plaintext
    }

    /// Decode and check only the header of a prepared Data record.
    ///
    /// # Panics
    /// Panics if the record prefix or Data header is invalid.
    pub fn check_data_header(&self, wire: &[u8]) -> u64 {
        let len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        let header = Header::decode_with_layout(&self.layout, &wire[4..][..len])
            .expect("decode benchmark Data header");
        header.check(&BINDING).expect("check benchmark Data header");
        assert_eq!(header.kind().unwrap(), Kind::Data);
        header.plaintext
    }

    /// Authenticate and open a freshly sealed benchmark record in place.
    ///
    /// # Panics
    /// Panics if the input is malformed or fails authentication.
    pub fn open<'a>(&self, wire: &'a mut [u8]) -> &'a [u8] {
        let len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        let (header, body) = wire[4..].split_at_mut(len);
        record::open(&self.crypto, header, body).expect("open benchmark record")
    }

    /// Count and encode a byte vector into the wire buffer, then seal in place.
    pub fn encode_and_seal(&self) -> Vec<u8> {
        let length = run::checked_data_message_lengths(&self.plaintext)
            .expect("count benchmark frame")
            .payload_frame;
        run::check_receive_credit_len::<ChaCha20Poly1305>(length, crate::MAX_ENCRYPTED_FRAME_BYTES)
            .expect("check benchmark frame cap");
        let request = Header::request(BINDING, Class::Lane, 1, length).expect("benchmark request");
        record::PreparedRecord::data::<ChaCha20Poly1305>(
            request,
            &self.layout,
            &self.plaintext,
            crate::network::message::Topic::Consensus,
            None,
            (Vec::new(), Vec::new()),
            false,
        )
        .expect("encode benchmark frame")
        .seal(&self.crypto)
        .expect("seal benchmark frame")
    }

    /// Prepare a sealed write outside timing, with a bounded in-memory transport.
    pub fn prepare_write(&self, max_write: usize) -> RecordWrite {
        assert!(max_write > 0);
        RecordWrite {
            writing: Writing {
                record: self.seal(),
                spare_raw: Vec::new(),
                offset: 0,
                class: None,
                tail: None,
                ownership: None,
                bytes: None,
            },
            sink: CountingWriter {
                max_write,
                bytes: 0,
                writes: 0,
                flushes: 0,
            },
        }
    }
}

/// A prepared record advanced by the actual production partial-write loop.
pub struct RecordWrite {
    writing: Writing,
    sink: CountingWriter,
}

impl RecordWrite {
    /// Drain the record and return `(bytes, write calls, flush calls)`.
    pub async fn finish(mut self) -> (usize, usize, usize) {
        while !self
            .writing
            .advance(&mut self.sink)
            .await
            .expect("write benchmark record")
        {}
        (self.sink.bytes, self.sink.writes, self.sink.flushes)
    }
}

struct CountingWriter {
    max_write: usize,
    bytes: usize,
    writes: usize,
    flushes: usize,
}

impl AsyncWrite for CountingWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = std::hint::black_box(bytes).len().min(self.max_write);
        self.bytes += written;
        self.writes += 1;
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.flushes += 1;
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// One authenticated source with real byte/count reservation owners.
pub struct ReleaseFixture {
    source: BoundSource,
}

impl Default for ReleaseFixture {
    fn default() -> Self {
        let frames = InboundFrameByteBudgets::new(256 * 1024, 128 * 1024, 256 * 1024, 2)
            .expect("benchmark frame budgets");
        assert!(frames.install_protected_sources(HashSet::new()));
        let pool = Pool::new(
            frames,
            InboundDispatchByteBudgets::new(256 * 1024, 128 * 1024, 4096)
                .expect("benchmark dispatch budgets"),
            Class::ORDINARY_HIGH.len(),
            [1024; CLASS_COUNT],
        )
        .expect("benchmark receive geometry");
        let key = KeyPair::try_from_seed(vec![31; 32], Algorithm::BlsNormal)
            .expect("benchmark source key");
        Self {
            source: pool
                .bind(&PeerId::new(key.public_key().clone()))
                .expect("bind benchmark source"),
        }
    }
}

impl ReleaseFixture {
    /// Reserve the only Lane count slot and register blocked notifications.
    /// Allocation, waiter registration and their first poll happen outside timing.
    pub fn prepare(&self, waiters: usize) -> ReleaseCase<'_> {
        let reservation = self.source.reserve(Class::Lane, 200).expect("free slot");
        let wake_count = Arc::new(WakeCount(AtomicUsize::new(0)));
        let waker = Waker::from(Arc::clone(&wake_count));
        let mut notifications = Vec::with_capacity(waiters);
        let mut registrations = Vec::with_capacity(waiters);
        for _ in 0..waiters {
            registrations.push(BlockedOnRelease::register(&self.source.pool));
            let mut notification = Box::pin(self.source.pool.changed.notified());
            notification.as_mut().enable();
            assert!(self.source.reserve(Class::Lane, 200).is_none());
            assert!(
                notification
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending()
            );
            notifications.push(notification);
        }
        ReleaseCase {
            reservation,
            notifications,
            _registrations: registrations,
            wake_count,
            waker,
        }
    }
}

struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// An outstanding real reservation and enabled, polled release notifications.
pub struct ReleaseCase<'a> {
    reservation: Reservation,
    notifications: Vec<Pin<Box<Notified<'a>>>>,
    _registrations: Vec<BlockedOnRelease<'a>>,
    wake_count: Arc<WakeCount>,
    waker: Waker,
}

impl ReleaseCase<'_> {
    /// Release all grant leases, wake blocked streams and observe their readiness.
    pub fn release(self) -> usize {
        let Self {
            reservation,
            mut notifications,
            _registrations,
            wake_count,
            waker,
        } = self;
        drop(reservation);
        for notification in &mut notifications {
            assert!(
                notification
                    .as_mut()
                    .poll(&mut Context::from_waker(&waker))
                    .is_ready()
            );
        }
        wake_count.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_authenticates_the_declared_size() {
        for size in [4096, 262_144] {
            let fixture = RecordFixture::new(size);
            assert_eq!(fixture.request_roundtrip(), size as u64);
        }
    }

    #[test]
    fn data_header_check_leaves_the_prepared_body_sealed() {
        let fixture = RecordFixture::new(4096);
        let mut wire = fixture.seal();
        assert_eq!(fixture.check_data_header(&wire), 4096);
        assert_eq!(fixture.open(&mut wire), fixture.plaintext);
    }

    #[tokio::test]
    async fn record_fixture_authenticates_and_drains_complete_and_partial_writes() {
        let fixture = RecordFixture::new(4096);
        let mut record = fixture.seal();
        assert_eq!(fixture.open(&mut record), fixture.plaintext);
        for max_write in [usize::MAX, 1024] {
            assert_eq!(
                fixture.prepare_write(max_write).finish().await,
                (record.len(), record.len().div_ceil(max_write), 1)
            );
        }
    }

    #[test]
    fn encoded_record_fixture_seals_the_canonical_vector() {
        let fixture = RecordFixture::new(4096);
        let mut wire = fixture.encode_and_seal();
        let len = u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        let (header, body) = wire[4..].split_at_mut(len);
        let expected = norito::encode_canonical(&fixture.plaintext).unwrap();
        assert_eq!(
            Header::decode(header).unwrap().plaintext,
            expected.len() as u64
        );
        assert_eq!(
            record::open(&fixture.crypto, header, body).unwrap(),
            expected.as_slice()
        );
    }

    #[test]
    fn release_fixture_wakes_exactly_registered_waiters_and_reuses_capacity() {
        let fixture = ReleaseFixture::default();
        for waiters in [0, 1, 8, 64, 0] {
            assert_eq!(fixture.prepare(waiters).release(), waiters);
            assert_eq!(fixture.source.pool.blocked.load(Ordering::SeqCst), 0);
        }
    }
}
