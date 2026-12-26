//! Single-use read circuits over admitted ordered streams. Each extension runs
//! a fresh hybrid handshake inside the previous authenticated record layers.
//! No socket is bound here. The shipping QUIC qualification gate still applies.
use super::*;
mod admission;
#[cfg(any(test, feature = "loopback-testing"))]
pub mod pinned;
mod public_reads;
#[cfg(any(test, feature = "private-read-quic"))]
pub mod quic;
mod relay;
pub use admission::{MAX_TICKET_TTL, ReadPuzzle};
use admission::{MINT_BUDGET, Opening};
use iroha_crypto::{
    Algorithm, PublicKey, sha256,
    soranet::{
        certificate::{RelayCertificateV2, RelayEndpointV2, leaf_certificate_spki_sha256},
        handshake::{
            self, RelayAuthenticationSignerV1, RelayAuthenticationVerifierV1, RuntimeParams,
        },
        pow, puzzle,
        record::{RecordEndpoint, RecordLayer, RecordStreamContext, RecordStreamKind},
    },
};
use public_reads::PinnedManifest;
pub use public_reads::{AuthorizedRead, PublicReadSource, single_file_plan};
pub use relay::{ReadRelay, ReadRelayLimits};
use sorafs_car::CarChunk;
use std::{
    future::Future,
    io,
    ops::Range,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};
iroha_crypto::define_soranet_record_io_adapters!(records);
/// ALPN of the private-read service. The general relay uses another one.
pub const PRIVATE_READ_ALPN: &[u8] = b"soranet-read/1";
/// Maximum size of one response.
pub const MAX_READ_BYTES: usize = 4 * 1024 * 1024;
const MAX_HELLO: usize = 16 * 1024;
const MAX_LIFETIME: Duration = Duration::from_secs(30);
const REQUEST_BYTES: usize = 1024;
const RESPONSE_BUCKET: usize = 16 * 1024;
const READY: &[u8; 4] = b"SCR1";

/// Local role on an admitted stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hop {
    /// First relay, sees the client.
    Entry,
    /// Intermediary, sees only neighbors.
    Middle,
    /// Serves an immutable read.
    Exit,
}
impl Hop {
    const ALL: [Self; 3] = [Self::Entry, Self::Middle, Self::Exit];
    fn from_flag(flag: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|hop| hop.flag() == flag)
    }
    fn next(self) -> Option<Self> {
        match self {
            Self::Entry => Some(Self::Middle),
            Self::Middle => Some(Self::Exit),
            Self::Exit => None,
        }
    }
    fn flag(self) -> u8 {
        match self {
            Self::Entry => 1,
            Self::Middle => 2,
            Self::Exit => 4,
        }
    }
    fn permits(self, d: &RelayDescriptor) -> bool {
        match self {
            Self::Entry => d.roles.entry,
            Self::Middle => d.roles.middle,
            Self::Exit => d.roles.exit(),
        }
    }
}

/// One public, immutable SoraFS read. No URL or user credentials are accepted.
#[derive(Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::ReadRequest")]
pub enum ReadRequest {
    /// Raw manifest by digest.
    Manifest([u8; 32]),
    /// A contiguous part of a manifest's payload.
    Range {
        /// Manifest digest.
        manifest: [u8; 32],
        /// First payload byte.
        first_byte: u64,
        /// Number of bytes.
        length: u32,
    },
}
impl fmt::Debug for ReadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadRequest([redacted])")
    }
}
impl ReadRequest {
    fn encode_frame(self) -> io::Result<[u8; REQUEST_BYTES]> {
        let encoded = norito::encode_canonical(&self).map_err(|_| refused())?;
        if encoded.len() > REQUEST_BYTES - 2 {
            return Err(refused());
        }
        let mut frame = [0; REQUEST_BYTES];
        frame[..2].copy_from_slice(&(encoded.len() as u16).to_be_bytes());
        frame[2..2 + encoded.len()].copy_from_slice(&encoded);
        Ok(frame)
    }
    fn decode_frame(frame: &[u8; REQUEST_BYTES]) -> io::Result<Self> {
        let end = usize::from(u16::from_be_bytes([frame[0], frame[1]])) + 2;
        if end > frame.len() || frame[end..].iter().any(|&b| b != 0) {
            return Err(refused());
        }
        norito::decode_canonical_with_limits(
            &frame[2..end],
            DecodeLimits::new(1024, 1024, 4096, 8192, 16),
        )
        .map_err(|_| refused())
    }
    fn permits_size(self, size: usize) -> bool {
        match self {
            Self::Manifest(_) => (1..=sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES).contains(&size),
            Self::Range { length, .. } => {
                size == length as usize && (1..=MAX_READ_BYTES).contains(&size)
            }
        }
    }
    fn response_buffer(self, size: usize, limit: usize) -> io::Result<Vec<u8>> {
        if !self.permits_size(size) {
            return Err(refused());
        }
        let padded = padded_size(size, limit)?;
        // Reserve the final bucket once. Growing an object-sized copy to add
        // padding can otherwise double its capacity at the exit.
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(padded).map_err(|_| refused())?;
        bytes.resize(padded, 0);
        Ok(bytes)
    }
}
/// Bytes to read through one circuit, with the digests that authenticate them.
#[derive(Clone, Copy)]
pub enum ReadItem<'a> {
    /// A manifest named by its digest.
    Manifest([u8; 32]),
    /// Contiguous chunks of one manifest's payload.
    Chunks {
        /// Manifest digest.
        manifest: [u8; 32],
        /// Chunks in payload order.
        chunks: &'a [CarChunk],
    },
}
impl ReadItem<'_> {
    fn request(self) -> io::Result<ReadRequest> {
        let (manifest, chunks) = match self {
            Self::Manifest(id) => return Ok(ReadRequest::Manifest(id)),
            Self::Chunks { manifest, chunks } => (manifest, chunks),
        };
        let offset = chunks.first().ok_or_else(refused)?.offset;
        let mut end = offset;
        for chunk in chunks {
            if chunk.offset != end || chunk.length == 0 {
                return Err(refused());
            }
            end = end.checked_add(chunk.length.into()).ok_or_else(refused)?;
        }
        let length = u32::try_from(end - offset).map_err(|_| refused())?;
        let request = ReadRequest::Range {
            manifest,
            first_byte: offset,
            length,
        };
        if !request.permits_size(length as usize) {
            return Err(refused());
        }
        Ok(request)
    }
    fn verify(self, mut bytes: &[u8]) -> io::Result<()> {
        let holds = match self {
            Self::Manifest(id) => *blake3::hash(bytes).as_bytes() == id,
            Self::Chunks { chunks, .. } => {
                chunks.iter().all(|chunk| {
                    bytes
                        .split_off(..chunk.length as usize)
                        .is_some_and(|part| *blake3::hash(part).as_bytes() == chunk.digest)
                }) && bytes.is_empty()
            }
        };
        holds.then_some(()).ok_or_else(refused)
    }
}

/// Group a verified plan's contiguous chunks into the fewest greedy reads of at
/// most `limit` bytes. Two adjacent groups always exceed the limit together, so
/// the number of circuits follows from the payload size, not the chunk count.
fn read_groups(chunks: &[CarChunk], limit: usize) -> Vec<Range<usize>> {
    let mut groups = Vec::<Range<usize>>::new();
    let mut size = 0;
    for (index, chunk) in chunks.iter().enumerate() {
        let length = chunk.length as usize;
        match groups.last_mut() {
            Some(group) if size + length <= limit => {
                group.end = index + 1;
                size += length;
            }
            _ => {
                groups.push(index..index + 1);
                size = length;
            }
        }
    }
    groups
}
fn padded_size(size: usize, limit: usize) -> io::Result<usize> {
    if size > MAX_READ_BYTES {
        return Err(refused());
    }
    let padded = size.max(1).next_multiple_of(RESPONSE_BUCKET);
    if padded > limit {
        return Err(refused());
    }
    Ok(padded)
}
trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
type Tunnel = Box<dyn Stream>;
fn refused() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "SoraNet private read refused")
}
fn now() -> io::Result<Duration> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| refused())
}
fn check_deadline(deadline: tokio::time::Instant) -> io::Result<()> {
    if tokio::time::Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
// A cooperative timeout cannot stop a synchronous callback or a late-ready
// future. Recheck both clocks before sending, extending or accessing content.
#[derive(Clone, Copy)]
struct ReadDeadline {
    at: Instant,
    expires: u64,
}
impl ReadDeadline {
    fn new(expires: u64, cutoff: Instant) -> io::Result<Self> {
        Self::within(expires, cutoff, MAX_LIFETIME)
    }

    fn within(expires: u64, cutoff: Instant, span: Duration) -> io::Result<Self> {
        let start = Instant::now();
        let left = Duration::from_secs(expires)
            .checked_sub(now()?)
            .ok_or_else(refused)?;
        let deadline = Self {
            at: cutoff.min(start + left.min(span)),
            expires,
        };
        deadline.check()?;
        Ok(deadline)
    }

    fn check(self) -> io::Result<()> {
        check_deadline(self.at)?;
        if now()?.as_secs() >= self.expires {
            return Err(refused());
        }
        Ok(())
    }

    // Ticket timestamps and the governed minimum TTL are whole seconds.
    // Once admitted the ordered stream retains the full circuit deadline.
    fn dial_window(self, expiries: [u64; 3], min_ttl: Duration) -> io::Result<Self> {
        self.check()?;
        let first = expiries.into_iter().min().ok_or_else(refused)?;
        let last_start = first.checked_sub(min_ttl.as_secs()).ok_or_else(refused)?;
        Self::new(self.expires.min(last_start), self.at)
    }

    fn writer<W>(self, inner: W) -> DeadlineWriter<W> {
        DeadlineWriter {
            inner,
            deadline: self,
        }
    }
}

// A copy or write_all may perform many writes in one poll. Check before each
// handoff, including the shutdown which drains the last encrypted record.
struct DeadlineWriter<W> {
    inner: W,
    deadline: ReadDeadline,
}
impl<W: AsyncWrite + Unpin> DeadlineWriter<W> {
    fn checked<T>(
        self: Pin<&mut Self>,
        op: impl FnOnce(Pin<&mut W>) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let this = self.get_mut();
        this.deadline.check()?;
        let value = std::task::ready!(op(Pin::new(&mut this.inner)))?;
        this.deadline.check()?;
        Poll::Ready(Ok(value))
    }
}
impl<W: AsyncWrite + Unpin> AsyncWrite for DeadlineWriter<W> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.checked(|writer| writer.poll_write(cx, buf))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.checked(|writer| writer.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.checked(|writer| writer.poll_shutdown(cx))
    }
}

// This profile permits exactly one request and one reply. A partial
// record surfaces as a read error. Even one complete extra byte is invalid.
async fn require_end(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<()> {
    if reader.read(&mut [0]).await? != 0 {
        return Err(refused());
    }
    Ok(())
}

async fn forward_bounded(
    mut reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin,
    limit: u64,
    deadline: ReadDeadline,
) -> io::Result<()> {
    let mut writer = deadline.writer(writer);
    let copied = tokio::io::copy(&mut (&mut reader).take(limit), &mut writer).await?;
    if copied == limit {
        require_end(&mut reader).await?;
    }
    writer.shutdown().await
}
async fn read_frame(io: &mut Tunnel, limit: usize) -> io::Result<Vec<u8>> {
    let len = usize::from(io.read_u16().await?);
    if len == 0 || len > limit {
        return Err(refused());
    }
    let mut bytes = vec![0; len];
    io.read_exact(&mut bytes).await?;
    Ok(bytes)
}
async fn write_frame(io: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    io.write_u16(u16::try_from(bytes.len()).map_err(|_| refused())?)
        .await?;
    io.write_all(bytes).await?;
    io.flush().await
}
/// The exact signed destination chosen for this link. A connector receives
/// no other relay addresses, alternate endpoints or application metadata.
#[derive(Clone)]
pub struct RelayTarget {
    /// Certified Ed25519 identity of this hop.
    pub relay_id: RelayId,
    endpoint: RelayEndpointV2,
    admission: Option<ReadDeadline>,
    deadline: ReadDeadline,
}
impl RelayTarget {
    fn dial_deadline(&self) -> ReadDeadline {
        self.admission.unwrap_or(self.deadline)
    }

    /// Address, TLS name and SPKI pin for the selected endpoint.
    pub fn endpoint(&self) -> &RelayEndpointV2 {
        &self.endpoint
    }

    /// Recheck the admission, circuit and certificate lifetimes after resolution
    /// and before making a connection. The guard dial must leave every ticket
    /// enough time for admission.
    ///
    /// # Errors
    /// Returns an error if a lifetime has ended or the clock is invalid.
    pub fn check_deadline(&self) -> io::Result<()> {
        self.dial_deadline().check()
    }

    /// Check the negotiated protocol and leaf key after the transport has
    /// verified the peer's certificate chain and the selected TLS server name.
    ///
    /// # Errors
    /// Refuses another ALPN, malformed DER and mismatched SPKI pins.
    pub fn verify_tls_peer(&self, alpn: &[u8], leaf_der: &[u8]) -> io::Result<()> {
        if alpn != PRIVATE_READ_ALPN
            || leaf_certificate_spki_sha256(leaf_der).ok() != Some(self.endpoint.tls_spki_sha256)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}
#[derive(Clone)]
struct Target {
    relay_id: RelayId,
    role: Hop,
    descriptor_commit: [u8; 32],
    puzzle: puzzle::Parameters,
    verifier: RelayAuthenticationVerifierV1,
    client: Vec<u8>,
    relay: Vec<u8>,
    binding: [u8; 32],
    endpoint: RelayEndpointV2,
    expires: u64,
}
fn certified_verifier(
    certificate: &RelayCertificateV2,
    digest: [u8; 32],
) -> io::Result<RelayAuthenticationVerifierV1> {
    let key = |algorithm, bytes| PublicKey::from_bytes(algorithm, bytes).map_err(|_| refused());
    RelayAuthenticationVerifierV1::try_new(
        key(Algorithm::Ed25519, &certificate.identity_ed25519)?,
        key(Algorithm::MlDsa, &certificate.identity_mldsa65)?,
        digest,
    )
    .map_err(|_| refused())
}
impl DirectoryChain {
    /// Whether this newer directory still vouches for the issuer, identity and
    /// transport keys under which `older` certified a relay.
    fn upholds(&self, older: &Self, id: &RelayId) -> bool {
        let certificate = |chain: &'_ Self| {
            let relay = chain
                .directory()
                .entries()
                .iter()
                .find(|r| r.relay_id == *id)?;
            Some(relay.certificate()?.certificate.clone())
        };
        let (Some(new), Some(old)) = (certificate(self), certificate(older)) else {
            return false;
        };
        self.directory().lists_issuer(&old.issuer_fingerprint)
            && new.identity_mldsa65 == old.identity_mldsa65
            && old.endpoints.iter().all(|endpoint| {
                new.endpoints
                    .iter()
                    .any(|other| other.tls_spki_sha256 == endpoint.tls_spki_sha256)
            })
    }

    fn target(&self, id: [u8; 32], role: Hop) -> io::Result<Target> {
        let directory = self.directory();
        let descriptor = directory
            .entries()
            .iter()
            .find(|d| d.relay_id == id && role.permits(d))
            .ok_or_else(refused)?;
        let bundle = descriptor.certificate().ok_or_else(refused)?;
        let cert = &bundle.certificate;
        let selected = descriptor.primary_endpoint().ok_or_else(refused)?;
        let endpoint = cert
            .endpoints
            .iter()
            .find(|e| e.quic_multiaddr == selected.url)
            .ok_or_else(refused)?;
        let now = now()?.as_secs();
        let end = directory
            .active_valid_until_at(now)
            .map_err(|_| refused())?
            .ok_or_else(refused)?;
        if !descriptor.is_pq_capable_at(now) || cert.identity_ed25519 != id {
            return Err(refused());
        }
        let digest = sha256(bundle.try_to_cbor().map_err(|_| refused())?);
        let verifier = certified_verifier(cert, digest)?;
        let client = handshake::update_suite_list(
            &handshake::DEFAULT_CLIENT_CAPABILITIES,
            &cert.handshake_suites,
            true,
        )
        .map_err(|_| refused())?;
        let relay = handshake::read_relay_capabilities(
            cert.descriptor_commit,
            role.flag(),
            &cert.handshake_suites,
        )
        .map_err(|_| refused())?;
        let mut hash = Blake3Hasher::new();
        hash.update(b"iroha.soranet.private.read.v1");
        hash.update(&self.commitment());
        hash.update(&id);
        hash.update(&[role.flag()]);
        Ok(Target {
            relay_id: id,
            role,
            descriptor_commit: cert.descriptor_commit,
            puzzle: self.read_puzzle().map_err(|_| refused())?,
            verifier,
            client,
            relay,
            binding: *hash.finalize().as_bytes(),
            endpoint: endpoint.clone(),
            expires: end.min(cert.valid_until as u64),
        })
    }
}
impl Target {
    fn destination(&self, deadline: ReadDeadline) -> RelayTarget {
        RelayTarget {
            relay_id: self.relay_id,
            endpoint: self.endpoint.clone(),
            admission: None,
            deadline,
        }
    }
    fn params(&self) -> io::Result<RuntimeParams<'_>> {
        let params = RuntimeParams {
            descriptor_commit: &self.descriptor_commit,
            client_capabilities: &self.client,
            relay_capabilities: &self.relay,
            tls_server_name: &self.endpoint.tls_server_name,
            transport_alpn: PRIVATE_READ_ALPN,
            resume_hash: Some(&self.binding),
            ..RuntimeParams::soranet_defaults()
        };
        handshake::validate_runtime_configuration(&params).map_err(|_| refused())?;
        Ok(params)
    }
    async fn establish(
        &self,
        mut stream: Tunnel,
        opening: Opening,
        deadline: ReadDeadline,
    ) -> io::Result<Tunnel> {
        let params = self.params()?;
        deadline.check()?;
        opening.check_window(self.puzzle, now()?)?;
        let Opening {
            hello,
            state,
            ticket,
        } = opening;
        let mut writer = deadline.writer(&mut stream);
        writer.write_u8(self.role.flag()).await?;
        write_frame(&mut writer, &ticket.to_bytes()).await?;
        write_frame(&mut writer, &hello).await?;
        let response = read_frame(&mut stream, MAX_HELLO).await?;
        deadline.check()?;
        let session =
            handshake::client_handle_relay_hello(state, &response, &self.verifier, &params)
                .map_err(|_| refused())?;
        protect(stream, session, RecordEndpoint::Client)
    }
}
fn protect(
    stream: Tunnel,
    session: handshake::SessionSecrets,
    endpoint: RecordEndpoint,
) -> io::Result<Tunnel> {
    let layer = RecordLayer::new(session.session_key, endpoint).map_err(|_| refused())?;
    let records = layer
        .stream(RecordStreamContext::new(
            RecordEndpoint::Client,
            RecordStreamKind::Bidirectional,
            0,
        ))
        .map_err(|_| refused())?;
    let (r, w) = tokio::io::split(stream);
    Ok(Box::new(tokio::io::join(
        records::RecordReader::new(r, records.opener),
        records::RecordWriter::new(w, records.sealer),
    )))
}
/// One planned path through one authenticated directory. Holding it grants no
/// authority: opening a circuit rechecks the path against that directory.
#[derive(Clone)]
pub struct ReadRoute {
    chain: Arc<DirectoryChain>,
    plan: Circuit,
}
impl ReadRoute {
    /// Take one current plan of a manager.
    ///
    /// # Errors
    /// Refuses an unknown plan and one the directory does not authorize.
    pub fn new(
        chain: &Arc<DirectoryChain>,
        manager: &CircuitManager,
        id: CircuitId,
    ) -> io::Result<Self> {
        let plan = manager
            .circuits
            .iter()
            .find(|plan| plan.id == id)
            .ok_or_else(refused)?;
        let route = Self {
            chain: Arc::clone(chain),
            plan: plan.clone(),
        };
        route.check()?;
        Ok(route)
    }

    fn check(&self) -> io::Result<()> {
        let at = now()?.as_secs();
        if at < self.plan.selected_at_unix
            || !circuit_is_authorised_by_directory(&self.plan, self.chain.directory(), at)
        {
            return Err(refused());
        }
        Ok(())
    }

    /// Open a single read circuit. The connector receives only the certified
    /// entry endpoint and must return an admitted ordered transport to it.
    /// A TLS connector must validate the configured server name and call
    /// [`RelayTarget::verify_tls_peer`] before opening the application stream.
    ///
    /// All three tickets are solved before the first dial. The circuit lifetime
    /// starts after that work.
    ///
    /// # Errors
    /// Refuses expired or ungoverned plans, shared infrastructure, a substituted
    /// hop, failed handshake or missing encrypted exit confirmation.
    pub async fn establish<F, U, S>(&self, connect: F) -> io::Result<EstablishedCircuit>
    where
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<S>>,
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        self.establish_until(Instant::now() + MINT_BUDGET + MAX_LIFETIME, connect)
            .await
    }

    // A client that pays the entry ticket, names the middle relay, sends part of
    // the flight for it and then stays silent while the result is held.
    #[cfg(test)]
    pub(super) async fn stall_at_entry<S>(
        &self,
        stream: S,
        flight: &[u8],
    ) -> io::Result<Box<dyn Send>>
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let entry = self.chain.target(self.plan.entry.relay_id, Hop::Entry)?;
        let deadline = ReadDeadline::new(entry.expires, Instant::now() + MAX_LIFETIME)?;
        let opening = entry.prepare(deadline).await?;
        let mut stream = entry.establish(Box::new(stream), opening, deadline).await?;
        stream.write_all(&self.plan.middle.relay_id).await?;
        stream.write_all(flight).await?;
        stream.flush().await?;
        Ok(Box::new(stream))
    }

    async fn establish_until<F, U, S>(
        &self,
        session_deadline: Instant,
        connect: F,
    ) -> io::Result<EstablishedCircuit>
    where
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<S>>,
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        check_deadline(session_deadline)?;
        self.check()?;
        let plan = &self.plan;
        let entry = self.chain.target(plan.entry.relay_id, Hop::Entry)?;
        let middle = self.chain.target(plan.middle.relay_id, Hop::Middle)?;
        let exit = self.chain.target(plan.exit.relay_id, Hop::Exit)?;
        let expires = plan
            .expires_at_unix
            .min(entry.expires)
            .min(middle.expires)
            .min(exit.expires);
        // Do all work locally before revealing an attempt to the guard.
        let search = ReadDeadline::within(expires, session_deadline, MINT_BUDGET)?;
        let (first, second, last) = timeout_at(search.at, async {
            tokio::try_join!(
                entry.prepare(search),
                middle.prepare(search),
                exit.prepare(search)
            )
        })
        .await??;
        let deadline = ReadDeadline::new(expires, session_deadline)?;
        timeout_at(deadline.at, async {
            // The first ticket solved waited for the other two.
            let current = now()?;
            for proof in [&first, &second, &last] {
                proof.check_window(entry.puzzle, current)?;
            }
            let dial = deadline.dial_window(
                [
                    first.ticket.expires_at,
                    second.ticket.expires_at,
                    last.ticket.expires_at,
                ],
                entry.puzzle.min_ticket_ttl(),
            )?;
            let mut destination = entry.destination(deadline);
            destination.admission = Some(dial);
            let admitted = timeout_at(dial.at, connect(destination)).await??;
            dial.check()?;
            let mut stream = entry.establish(Box::new(admitted), first, deadline).await?;
            for (hop, opening) in [(middle, second), (exit, last)] {
                deadline.check()?;
                opening.check_window(hop.puzzle, now()?)?;
                let mut writer = deadline.writer(&mut stream);
                writer.write_all(&hop.relay_id).await?;
                writer.flush().await?;
                stream = hop.establish(stream, opening, deadline).await?;
            }
            let mut ready = [0; 4];
            stream.read_exact(&mut ready).await?;
            if &ready != READY {
                return Err(refused());
            }
            deadline.check()?;
            Ok(EstablishedCircuit { stream, deadline })
        })
        .await?
    }
}

/// An authenticated, one-use read path. Its stream is never exposed.
pub struct EstablishedCircuit {
    stream: Tunnel,
    deadline: ReadDeadline,
}
impl EstablishedCircuit {
    /// Consume the path for one digest-checked read. Never retries directly.
    ///
    /// # Errors
    /// Returns an error on expiry, protocol failure, excessive size or a wrong digest.
    pub async fn read(self, item: ReadItem<'_>) -> io::Result<Vec<u8>> {
        self.read_bounded(item, MAX_READ_BYTES).await
    }

    async fn read_bounded(
        mut self,
        item: ReadItem<'_>,
        buffer_limit: usize,
    ) -> io::Result<Vec<u8>> {
        self.deadline.check()?;
        timeout_at(self.deadline.at, async {
            let mut writer = self.deadline.writer(&mut self.stream);
            writer.write_all(&item.request()?.encode_frame()?).await?;
            writer.shutdown().await?;
            read_response(&mut self.stream, item, buffer_limit, self.deadline).await
        })
        .await?
    }
}

async fn read_response(
    stream: &mut (impl AsyncRead + Unpin),
    item: ReadItem<'_>,
    buffer_limit: usize,
    deadline: ReadDeadline,
) -> io::Result<Vec<u8>> {
    let size = stream.read_u32().await? as usize;
    deadline.check()?;
    let mut bytes = item.request()?.response_buffer(size, buffer_limit)?;
    stream.read_exact(&mut bytes).await?;
    require_end(stream).await?;
    if bytes[size..].iter().any(|&b| b != 0) {
        return Err(refused());
    }
    bytes.truncate(size);
    item.verify(&bytes)?;
    deadline.check()?;
    Ok(bytes)
}

/// Fetch a public SoraFS payload using one single-use circuit for the manifest
/// and one for each group of contiguous chunks. The manifest ID must come from
/// the caller's trusted pin state. Hops use fresh puzzle tickets. The
/// application never sends a client ID, storage ticket or direct fallback request.
///
/// `route` supplies the current directory and plan before every circuit, so a
/// rotation or a withdrawn guard takes effect at the next one. A failed circuit
/// is repeated only when the directory changed while it was running.
///
/// # Errors
/// Rejects transport or compliance conflicts before connecting, and rejects
/// invalid manifests, plans, chunks, payloads and CAR proofs before return.
pub async fn fetch_private<N, F, U, S>(
    mut route: N,
    config: &crate::OrchestratorConfig,
    plan: &sorafs_car::CarBuildPlan,
    manifest_id: [u8; 32],
    mut connect: F,
) -> io::Result<Vec<u8>>
where
    N: FnMut() -> io::Result<ReadRoute>,
    F: FnMut(RelayTarget) -> U,
    U: Future<Output = io::Result<S>>,
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    use crate::TransportPolicy;
    let started = Instant::now();
    if config.transport_policy == TransportPolicy::DirectOnly
        || config.policy_override.transport_policy == Some(TransportPolicy::DirectOnly)
        || config.write_mode.enforces_pq_only()
        || !config.fetch.verify_lengths
        || !config.fetch.verify_digests
        || config
            .compliance
            .decision_for_digest(plan.payload_digest.as_bytes())
            .reason()
            .is_some()
        || config
            .compliance
            .decision_for_digest(&manifest_id)
            .reason()
            .is_some()
        || plan.content_length > sorafs_car::multi_fetch::MAX_EAGER_PAYLOAD_BYTES
    {
        return Err(refused());
    }
    let limits = crate::bounded_fetch_options(&config.fetch).map_err(|_| refused())?;
    let deadline = started + limits.session_timeout;
    limits.validate_plan_limits(plan).map_err(|_| refused())?;
    let geometry = plan.validate().map_err(|_| refused())?;
    let limit = limits.max_buffered_bytes;
    // Even an empty payload requires one bucket for its manifest.
    padded_size(geometry.max_chunk_len(), limit)?;
    timeout_at(deadline, async {
        // Tokio checks the timer at yield points. Validate the clock on
        // both sides of synchronous plan, manifest and CAR verification.
        check_deadline(deadline)?;
        let item = ReadItem::Manifest(manifest_id);
        let raw = read_current(&mut route, &mut connect, item, limit, deadline).await?;
        let manifest = PinnedManifest::decode(manifest_id, &raw, plan)?;
        drop(raw);
        check_deadline(deadline)?;
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(plan.content_length as usize)
            .map_err(|_| refused())?;
        let buckets = limit.min(MAX_READ_BYTES) / RESPONSE_BUCKET * RESPONSE_BUCKET;
        for group in read_groups(&plan.chunks, buckets) {
            let chunks = &plan.chunks[group];
            if chunks[0].offset != payload.len() as u64 {
                return Err(refused());
            }
            let item = ReadItem::Chunks {
                manifest: manifest_id,
                chunks,
            };
            let bytes = read_current(&mut route, &mut connect, item, limit, deadline).await?;
            if payload.len() + bytes.len() > plan.content_length as usize {
                return Err(refused());
            }
            payload.extend_from_slice(&bytes);
        }
        check_deadline(deadline)?;
        manifest.verify(plan, &payload)?;
        check_deadline(deadline)?;
        Ok(payload)
    })
    .await?
}

async fn read_current<N, F, U, S>(
    route: &mut N,
    connect: &mut F,
    item: ReadItem<'_>,
    limit: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>>
where
    N: FnMut() -> io::Result<ReadRoute>,
    F: FnMut(RelayTarget) -> U,
    U: Future<Output = io::Result<S>>,
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let mut current = route()?;
    loop {
        check_deadline(deadline)?;
        let attempt = async {
            current
                .establish_until(deadline, &mut *connect)
                .await?
                .read_bounded(item, limit)
                .await
        };
        let error = match attempt.await {
            Ok(bytes) => return Ok(bytes),
            Err(error) => error,
        };
        let newest = route()?;
        if newest.chain.epoch() <= current.chain.epoch() {
            return Err(error);
        }
        current = newest;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_dial_reserves_the_minimum_ttl_for_the_earliest_ticket_only_during_setup() {
        let start = now().unwrap().as_secs();
        let circuit = ReadDeadline::new(start + 300, Instant::now() + MAX_LIFETIME).unwrap();
        let ttl = Duration::from_secs(30);
        let dial = circuit
            .dial_window([start + 70, start + 42, start + 80], ttl)
            .unwrap();
        assert_eq!(dial.expires, start + 12);
        assert!(dial.at < circuit.at);
        assert_eq!(circuit.expires, start + 300);
        let long = circuit.dial_window([start + 500; 3], ttl).unwrap();
        assert_eq!(long.at, circuit.at);
        assert_eq!(long.expires, circuit.expires);
        assert!(circuit.dial_window([start + 29; 3], ttl).is_err());
        assert!(
            circuit
                .dial_window([0, start + 60, start + 60], ttl)
                .is_err()
        );
    }

    fn chunk(offset: u64, bytes: &[u8]) -> CarChunk {
        CarChunk {
            offset,
            length: bytes.len() as u32,
            digest: *blake3::hash(bytes).as_bytes(),
        }
    }

    #[tokio::test]
    async fn response_limits_reject_invalid_headers_before_reading_the_body() {
        let deadline = ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap();
        let bucket = RESPONSE_BUCKET;
        let manifest_limit = sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES;
        assert!(ReadRequest::Manifest([1; 32]).permits_size(manifest_limit));
        for (expected, size, limit) in [
            (None, manifest_limit + 1, MAX_READ_BYTES),
            (None, 0, bucket),
            (None, bucket + 1, bucket + 1),
            (Some(bucket), bucket - 1, bucket),
            (Some(bucket), bucket + 1, 2 * bucket),
            (Some(bucket + 1), bucket + 1, bucket + 1),
        ] {
            let chunks = [chunk(0, &vec![7; expected.unwrap_or(1)])];
            let item = match expected {
                None => ReadItem::Manifest([1; 32]),
                Some(_) => ReadItem::Chunks {
                    manifest: [1; 32],
                    chunks: &chunks,
                },
            };
            let mut wire = (size as u32).to_be_bytes().to_vec();
            wire.push(42);
            let mut stream = wire.as_slice();
            let error = read_response(&mut stream, item, limit, deadline)
                .await
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(stream, &[42]);
        }
    }

    #[tokio::test]
    async fn response_requires_exact_padding_digests_and_eof() {
        let deadline = ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap();
        let chunks = [chunk(9, b"x"), chunk(10, b"yz")];
        let item = ReadItem::Chunks {
            manifest: [1; 32],
            chunks: &chunks,
        };
        let mut wire = 3_u32.to_be_bytes().to_vec();
        wire.extend(b"xyz");
        wire.resize(4 + RESPONSE_BUCKET, 0);
        let read = async |bytes: &[u8]| {
            let mut stream = bytes;
            read_response(&mut stream, item, RESPONSE_BUCKET, deadline).await
        };
        assert_eq!(read(&wire).await.unwrap(), b"xyz");
        assert!(read(&wire[..wire.len() - 1]).await.is_err());
        // Each byte of each chunk and of the padding is authenticated.
        for index in [4, 5, 6, 7, wire.len() - 1] {
            wire[index] ^= 1;
            assert!(read(&wire).await.is_err());
            wire[index] ^= 1;
        }
        wire.push(0);
        assert!(read(&wire).await.is_err());
    }

    #[test]
    fn read_items_accept_only_contiguous_bounded_chunks() {
        let request = |chunks: &[CarChunk]| {
            ReadItem::Chunks {
                manifest: [4; 32],
                chunks,
            }
            .request()
        };
        assert!(matches!(
            request(&[chunk(5, b"ab"), chunk(7, b"c")]).unwrap(),
            ReadRequest::Range {
                first_byte: 5,
                length: 3,
                ..
            }
        ));
        for invalid in [
            vec![],
            vec![chunk(0, b"")],
            vec![chunk(5, b"ab"), chunk(8, b"c")],
            vec![chunk(5, b"ab"), chunk(6, b"c")],
            vec![chunk(u64::MAX, b"ab")],
            vec![
                chunk(0, &vec![0; MAX_READ_BYTES]),
                chunk(MAX_READ_BYTES as u64, b"c"),
            ],
        ] {
            assert!(request(&invalid).is_err());
        }
    }

    // The default session must cover the largest object at the most expensive
    // approved puzzle. The three searches run together. Their expected maximum
    // is 11/6 of one mean, which covers 32 circuits with little variance.
    #[test]
    fn the_largest_object_fits_the_default_session_at_production_cost() {
        const SEARCH: Duration = Duration::from_secs(8);
        const TRANSFER: Duration = Duration::from_secs(8);
        let largest = sorafs_car::multi_fetch::MAX_EAGER_PAYLOAD_BYTES;
        let limit = MAX_READ_BYTES as u32;
        let mut worst = 0;
        for sizes in [
            vec![limit],
            vec![1, limit],
            vec![limit / 2 + 1],
            vec![limit / 3 + 1],
            vec![64 * 1024],
            vec![512 * 1024, 7],
        ] {
            let mut chunks = Vec::new();
            let mut offset = 0;
            for size in sizes.iter().cycle() {
                let length = (*size).min(u32::try_from(largest - offset).unwrap_or(limit));
                if length == 0 {
                    break;
                }
                chunks.push(CarChunk {
                    offset,
                    length,
                    digest: [0; 32],
                });
                offset += u64::from(length);
            }
            assert_eq!(offset, largest);
            let groups = read_groups(&chunks, MAX_READ_BYTES);
            assert_eq!(groups.iter().map(Range::len).sum::<usize>(), chunks.len());
            for group in &groups {
                let size: u64 = chunks[group.clone()].iter().map(|c| c.length as u64).sum();
                assert!((1..=MAX_READ_BYTES as u64).contains(&size));
            }
            worst = worst.max(groups.len());
        }
        assert!(worst <= 31, "{worst}");
        let circuits = 1 + worst as u32;
        let session = crate::FetchOptions::default().session_timeout;
        assert!(circuits * (SEARCH * 11 / 6 + TRANSFER) < session);
        assert!(MINT_BUDGET + MAX_LIFETIME < session);
    }

    #[test]
    fn read_deadlines_never_extend_a_parent_or_outlive_a_certificate() {
        let start = Instant::now();
        let current = now().unwrap().as_secs();
        let cutoff = start + Duration::from_secs(10);
        let first = ReadDeadline::new(current + 60, cutoff).unwrap();
        assert_eq!(first.at, cutoff);
        let second = ReadDeadline::new(current + 5, first.at).unwrap();
        assert!(second.at < first.at);
        assert!(ReadDeadline::new(current, cutoff).is_err());
        assert!(ReadDeadline::new(current + 60, start).is_err());
        assert!(
            ReadDeadline {
                expires: current,
                ..first
            }
            .check()
            .is_err()
        );
        assert!(ReadDeadline { at: start, ..first }.check().is_err());
    }

    #[tokio::test]
    async fn forwarding_fails_if_fin_completes_in_one_poll_after_expiry() {
        struct LateFin {
            at: Instant,
            finished: bool,
        }
        impl AsyncWrite for LateFin {
            fn poll_write(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
                buf: &[u8],
            ) -> Poll<io::Result<usize>> {
                Poll::Ready(Ok(buf.len()))
            }
            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
            fn poll_shutdown(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
            ) -> Poll<io::Result<()>> {
                // Deliberately do not yield to the outer cooperative timer.
                while Instant::now() < self.at {
                    std::thread::sleep(self.at.saturating_duration_since(Instant::now()));
                }
                self.finished = true;
                Poll::Ready(Ok(()))
            }
        }
        let at = Instant::now() + Duration::from_millis(100);
        let deadline = ReadDeadline::new(u64::MAX, at).unwrap();
        let mut sink = LateFin {
            at,
            finished: false,
        };
        let result = timeout_at(at, forward_bounded(&b"ok"[..], &mut sink, 4, deadline))
            .await
            .expect("the writer never yielded");
        assert!(sink.finished);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);

        let mut bytes = Vec::new();
        let mut writer = deadline.writer(&mut bytes);
        assert!(writer.write_all(b"late").await.is_err());
        assert!(writer.flush().await.is_err());
        assert!(writer.shutdown().await.is_err());
        assert!(bytes.is_empty());
    }

    #[tokio::test]
    async fn forwarding_requires_fin_and_never_silently_truncates_a_stream() {
        let deadline = ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap();
        for bytes in [b"ok".as_slice(), b"full", b"extra"] {
            let mut sink = Vec::new();
            let result = forward_bounded(bytes, &mut sink, 4, deadline).await;
            assert_eq!(result.is_ok(), bytes.len() <= 4);
            assert_eq!(sink, &bytes[..bytes.len().min(4)]);
        }
        let (mut sender, mut receiver) = tokio::io::duplex(16);
        sender.write_all(b"X").await.unwrap();
        assert!(require_end(&mut receiver).await.is_err());
        sender.shutdown().await.unwrap();
        require_end(&mut receiver).await.unwrap();
    }

    #[test]
    fn request_frames_have_one_size_and_reject_noncanonical_padding() {
        for request in [
            ReadRequest::Manifest([3; 32]),
            ReadRequest::Range {
                manifest: [4; 32],
                first_byte: u64::MAX,
                length: 1,
            },
        ] {
            let mut frame = request.encode_frame().unwrap();
            assert_eq!(frame.len(), REQUEST_BYTES);
            assert_eq!(ReadRequest::decode_frame(&frame).unwrap(), request);
            assert_eq!(format!("{request:?}"), "ReadRequest([redacted])");
            frame[REQUEST_BYTES - 1] = 1;
            assert!(ReadRequest::decode_frame(&frame).is_err());
            frame[..2].fill(0xff);
            assert!(ReadRequest::decode_frame(&frame).is_err());
        }
    }

    #[test]
    fn hop_flags_name_exactly_one_role() {
        for hop in Hop::ALL {
            assert_eq!(Hop::from_flag(hop.flag()), Some(hop));
        }
        assert!(
            [0, 3, 5, 6, 7, 8, 255]
                .into_iter()
                .all(|flag| Hop::from_flag(flag).is_none())
        );
    }
}
