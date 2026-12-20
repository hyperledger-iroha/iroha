//! Single-use read circuits over admitted ordered streams. Each extension runs
//! a fresh hybrid handshake inside the previous authenticated record layers.
//! No listener is opened here. The shipping QUIC qualification gate still applies.
use super::*;
mod admission;
mod public_reads;
#[cfg(any(test, feature = "private-read-quic"))]
pub mod quic;
use admission::Opening;
pub use admission::{ReadPuzzle, ReadRelay};
use iroha_crypto::{
    Algorithm, PublicKey, sha256,
    soranet::{
        certificate::{RelayEndpointV2, leaf_certificate_spki_sha256},
        handshake::{
            self, RelayAuthenticationSignerV1, RelayAuthenticationVerifierV1, RuntimeParams,
        },
        pow, puzzle,
        record::{RecordEndpoint, RecordLayer, RecordStreamContext, RecordStreamKind},
    },
};
use public_reads::PinnedManifest;
pub use public_reads::{AuthorizedRead, PublicReadSource};
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};
iroha_crypto::define_soranet_record_io_adapters!(records);
/// Maximum size of one immutable object.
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

/// One public, immutable SoraFS object. No URL or user credentials are accepted.
#[derive(Clone, Copy, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::soranet::ReadRequest")]
pub enum ReadRequest {
    /// Raw manifest by digest.
    Manifest([u8; 32]),
    /// An immutable chunk belonging to a manifest.
    Chunk {
        /// Manifest digest.
        manifest: [u8; 32],
        /// Requested chunk digest.
        digest: [u8; 32],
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
        let limit = match self {
            Self::Manifest(_) => sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES,
            Self::Chunk { .. } => MAX_READ_BYTES,
        };
        (1..=limit).contains(&size)
    }
    fn matches(self, bytes: &[u8]) -> bool {
        let digest = match self {
            Self::Manifest(id) => id,
            Self::Chunk { digest, .. } => digest,
        };
        self.permits_size(bytes.len()) && *blake3::hash(bytes).as_bytes() == digest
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
        let start = Instant::now();
        let left = Duration::from_secs(expires)
            .checked_sub(now()?)
            .ok_or_else(refused)?;
        let deadline = Self {
            at: cutoff.min(start + left.min(MAX_LIFETIME)),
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
        if alpn != handshake::SORANET_QUIC_ALPN
            || leaf_certificate_spki_sha256(leaf_der).ok() != Some(self.endpoint.tls_spki_sha256)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}
struct Target {
    relay_id: RelayId,
    descriptor_commit: [u8; 32],
    puzzle: puzzle::Parameters,
    verifier: RelayAuthenticationVerifierV1,
    client: Vec<u8>,
    relay: Vec<u8>,
    binding: [u8; 32],
    endpoint: RelayEndpointV2,
    expires: u64,
}
impl DirectoryChain {
    fn target(&self, id: [u8; 32], role: Hop) -> io::Result<Target> {
        let directory = self.directory();
        let descriptor = directory
            .entries()
            .iter()
            .find(|d| d.relay_id == id && role.permits(d))
            .ok_or_else(refused)?;
        let bundle = descriptor.certificate().ok_or_else(refused)?;
        let cert = &bundle.certificate;
        let selected = descriptor
            .preferred_endpoint((role == Hop::Exit).then_some(EndpointTag::NoritoStream))
            .ok_or_else(refused)?;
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
        let verifier = RelayAuthenticationVerifierV1::try_new(
            PublicKey::from_bytes(Algorithm::Ed25519, &cert.identity_ed25519)
                .map_err(|_| refused())?,
            PublicKey::from_bytes(Algorithm::MlDsa, &cert.identity_mldsa65)
                .map_err(|_| refused())?,
            sha256(bundle.try_to_cbor().map_err(|_| refused())?),
        )
        .map_err(|_| refused())?;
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
        write_frame(&mut writer, &ticket.to_bytes()).await?;
        write_frame(&mut writer, &hello).await?;
        let response = read_frame(&mut stream, MAX_HELLO).await?;
        deadline.check()?;
        let session =
            handshake::client_handle_relay_hello(state, &response, &self.verifier, &params)
                .map_err(|_| refused())?;
        protect(stream, session, RecordEndpoint::Client)
    }
    async fn accept(
        self,
        mut stream: Tunnel,
        relay: &ReadRelay<'_>,
        deadline: ReadDeadline,
    ) -> io::Result<Tunnel> {
        if relay.signer.verifier() != self.verifier {
            return Err(refused());
        }
        let ticket = {
            if usize::from(stream.read_u16().await?) != pow::TICKET_LEN {
                return Err(refused());
            }
            let mut raw = zeroize::Zeroizing::new([0; pow::TICKET_LEN]);
            stream.read_exact(&mut raw[..]).await?;
            pow::Ticket::parse(&raw[..]).map_err(|_| refused())?
        };
        let hello = read_frame(&mut stream, MAX_HELLO).await?;
        deadline.check()?;
        let metadata = handshake::inspect_client_hello(&hello).map_err(|_| refused())?;
        if metadata.client_capabilities() != self.client
            || metadata.resume_hash() != Some(&self.binding[..])
        {
            return Err(refused());
        }
        let (response, session) = relay.authenticate(self, ticket, hello, deadline).await?;
        deadline.check()?;
        write_frame(&mut deadline.writer(&mut stream), &response).await?;
        protect(stream, session, RecordEndpoint::Relay)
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
/// An authenticated, one-use read path. Dropping the bound plan or changing
/// the directory requires dropping the path first. Its stream is never exposed.
pub struct EstablishedCircuit<'a> {
    stream: Tunnel,
    deadline: ReadDeadline,
    _chain: &'a DirectoryChain,
    _manager: &'a CircuitManager,
}
impl DirectoryChain {
    /// Open a single read circuit. The connector receives only the certified
    /// entry endpoint and must return an admitted ordered transport to it.
    /// A TLS connector must validate the configured server name and call
    /// [`RelayTarget::verify_tls_peer`] before opening the application stream.
    ///
    /// # Errors
    /// Refuses expired or ungoverned plans, shared infrastructure, a substituted
    /// hop, failed handshake or missing encrypted exit confirmation.
    pub async fn establish<'a, F, U, S>(
        &'a self,
        manager: &'a CircuitManager,
        id: CircuitId,
        connect: F,
    ) -> io::Result<EstablishedCircuit<'a>>
    where
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<S>>,
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        self.establish_until(
            manager,
            id,
            tokio::time::Instant::now() + MAX_LIFETIME,
            connect,
        )
        .await
    }

    async fn establish_until<'a, F, U, S>(
        &'a self,
        manager: &'a CircuitManager,
        id: CircuitId,
        session_deadline: tokio::time::Instant,
        connect: F,
    ) -> io::Result<EstablishedCircuit<'a>>
    where
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<S>>,
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let cutoff = session_deadline.min(tokio::time::Instant::now() + MAX_LIFETIME);
        check_deadline(cutoff)?;
        let directory = self.directory();
        let plan = manager
            .circuits
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(refused)?;
        let selected = now()?.as_secs();
        if selected < plan.selected_at_unix
            || !circuit_is_authorised_by_directory(plan, directory, selected)
        {
            return Err(refused());
        }
        let entry = self.target(plan.entry.relay_id, Hop::Entry)?;
        let middle = self.target(plan.middle.relay_id, Hop::Middle)?;
        let exit = self.target(plan.exit.relay_id, Hop::Exit)?;
        let expires = plan
            .expires_at_unix
            .min(entry.expires)
            .min(middle.expires)
            .min(exit.expires);
        let deadline = ReadDeadline::new(expires, cutoff)?;
        timeout_at(deadline.at, async {
            // Do all work locally before revealing an attempt to the guard.
            let first = entry.prepare(deadline).await?;
            let second = middle.prepare(deadline).await?;
            let last = exit.prepare(deadline).await?;
            // A narrow ticket window can close while a later hop is solving.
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
            Ok(EstablishedCircuit {
                stream,
                deadline,
                _chain: self,
                _manager: manager,
            })
        })
        .await?
    }
}
impl EstablishedCircuit<'_> {
    /// Consume the path for one digest-checked read. Never retries directly.
    ///
    /// # Errors
    /// Returns an error on expiry, protocol failure, excessive size or a wrong digest.
    pub async fn read(self, request: ReadRequest) -> io::Result<Vec<u8>> {
        self.read_bounded(request, MAX_READ_BYTES, None).await
    }

    async fn read_bounded(
        mut self,
        request: ReadRequest,
        buffer_limit: usize,
        expected_size: Option<usize>,
    ) -> io::Result<Vec<u8>> {
        self.deadline.check()?;
        timeout_at(self.deadline.at, async {
            let mut writer = self.deadline.writer(&mut self.stream);
            writer.write_all(&request.encode_frame()?).await?;
            writer.shutdown().await?;
            read_response(
                &mut self.stream,
                request,
                buffer_limit,
                expected_size,
                self.deadline,
            )
            .await
        })
        .await?
    }
}

async fn read_response(
    stream: &mut (impl AsyncRead + Unpin),
    request: ReadRequest,
    buffer_limit: usize,
    expected_size: Option<usize>,
    deadline: ReadDeadline,
) -> io::Result<Vec<u8>> {
    let size = stream.read_u32().await? as usize;
    deadline.check()?;
    if expected_size.is_some_and(|expected| size != expected) {
        return Err(refused());
    }
    let mut bytes = request.response_buffer(size, buffer_limit)?;
    stream.read_exact(&mut bytes).await?;
    require_end(stream).await?;
    if bytes[size..].iter().any(|&b| b != 0) {
        return Err(refused());
    }
    bytes.truncate(size);
    if !request.matches(&bytes) {
        return Err(refused());
    }
    deadline.check()?;
    Ok(bytes)
}

impl DirectoryChain {
    /// Serve one already admitted stream. The connector can only be asked for
    /// the next certified relay. The exit reader selects an operator-approved
    /// [`PublicReadSource`] and returns its request-bound [`AuthorizedRead`].
    /// Ticket verification and durable consumption precede the relay handshake
    /// response. Outer transports still enforce endpoint authentication, peer
    /// quotas and transport-level limits before handing off a stream.
    ///
    /// # Errors
    /// Rejects identity, role, handshake, directory, read and integrity failures.
    /// Returns `InvalidInput` before reading a flight when the replay ledger
    /// cannot retain tickets for the full approved window.
    pub async fn serve_hop<S, F, U, T, R, V>(
        &self,
        role: Hop,
        relay: &ReadRelay<'_>,
        stream: S,
        connect: F,
        read: R,
    ) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<T>>,
        T: AsyncRead + AsyncWrite + Send + Unpin,
        R: FnOnce(ReadRequest) -> V,
        V: Future<Output = io::Result<AuthorizedRead>>,
    {
        let _slot = relay
            .streams
            .try_acquire()
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
        let cutoff = Instant::now() + MAX_LIFETIME;
        let local = self.target(relay.id, role)?;
        // Handles outlive directory heads. A shorter individual ticket must
        // not mask a ledger that cannot accommodate the new policy.
        if relay.ledger_ttl < local.puzzle.max_future_skew() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private-read ledger TTL is shorter than the approved maximum future skew",
            ));
        }
        let deadline = ReadDeadline::new(local.expires, cutoff)?;
        timeout_at(deadline.at, async {
            let mut inbound = local.accept(Box::new(stream), relay, deadline).await?;
            deadline.check()?;
            if let Some(next) = role.next() {
                let mut id = [0; 32];
                inbound.read_exact(&mut id).await?;
                if !self.directory().independent(&id, &[relay.id]) {
                    return Err(refused());
                }
                let target = self.target(id, next)?;
                let next_deadline =
                    ReadDeadline::new(target.expires.min(deadline.expires), deadline.at)?;
                timeout_at(next_deadline.at, async {
                    next_deadline.check()?;
                    let outbound = connect(target.destination(next_deadline)).await?;
                    next_deadline.check()?;
                    // Propagate each FIN independently. The uplink completes
                    // first, while the client is still waiting for the reply.
                    let (client_r, client_w) = tokio::io::split(inbound);
                    let (peer_r, peer_w) = tokio::io::split(outbound);
                    tokio::try_join!(
                        forward_bounded(client_r, peer_w, 128 * 1024, next_deadline),
                        forward_bounded(
                            peer_r,
                            client_w,
                            (MAX_READ_BYTES * 2) as u64,
                            next_deadline
                        )
                    )?;
                    next_deadline.check()
                })
                .await?
            } else {
                let mut writer = deadline.writer(&mut inbound);
                writer.write_all(READY).await?;
                writer.flush().await?;
                let mut frame = [0; REQUEST_BYTES];
                inbound.read_exact(&mut frame).await?;
                require_end(&mut inbound).await?;
                let request = ReadRequest::decode_frame(&frame)?;
                deadline.check()?;
                let response = read(request).await?;
                deadline.check()?;
                let (size, bytes) = response.into_response(request)?;
                let mut writer = deadline.writer(inbound);
                writer.write_u32(size as u32).await?;
                writer.write_all(&bytes).await?;
                writer.shutdown().await
            }
        })
        .await?
    }
}

impl DirectoryChain {
    /// Fetch a public SoraFS payload using one single-use circuit for each
    /// manifest and chunk. The manifest ID must come from the caller's trusted
    /// pin state. Hops use fresh puzzle tickets. The application never sends
    /// a client ID, storage ticket or direct fallback request.
    ///
    /// # Errors
    /// Rejects transport or compliance conflicts before connecting, and rejects
    /// invalid manifests, plans, chunks, payloads and CAR proofs before return.
    pub async fn fetch_private<F, U, S>(
        &self,
        manager: &CircuitManager,
        id: CircuitId,
        config: &crate::OrchestratorConfig,
        plan: &sorafs_car::CarBuildPlan,
        manifest_id: [u8; 32],
        mut connect: F,
    ) -> io::Result<Vec<u8>>
    where
        F: FnMut(RelayTarget) -> U,
        U: Future<Output = io::Result<S>>,
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        use crate::TransportPolicy;
        let started = tokio::time::Instant::now();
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
        tokio::time::timeout_at(deadline, async {
            // Tokio checks the timer at yield points. Validate the clock on
            // both sides of synchronous plan, manifest and CAR verification.
            check_deadline(deadline)?;
            let raw = self
                .establish_until(manager, id, deadline, &mut connect)
                .await?
                .read_bounded(ReadRequest::Manifest(manifest_id), limit, None)
                .await?;
            let manifest = PinnedManifest::decode(manifest_id, &raw, plan)?;
            drop(raw);
            check_deadline(deadline)?;
            let mut payload = Vec::new();
            payload
                .try_reserve_exact(plan.content_length as usize)
                .map_err(|_| refused())?;
            for chunk in &plan.chunks {
                if chunk.offset != payload.len() as u64
                    || chunk.offset.saturating_add(u64::from(chunk.length)) > plan.content_length
                {
                    return Err(refused());
                }
                check_deadline(deadline)?;
                let bytes = self
                    .establish_until(manager, id, deadline, &mut connect)
                    .await?
                    .read_bounded(
                        ReadRequest::Chunk {
                            manifest: manifest_id,
                            digest: chunk.digest,
                        },
                        limit,
                        Some(chunk.length as usize),
                    )
                    .await?;
                payload.extend_from_slice(&bytes);
            }
            check_deadline(deadline)?;
            manifest.verify(plan, &payload)?;
            check_deadline(deadline)?;
            Ok(payload)
        })
        .await?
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

    #[tokio::test]
    async fn response_limits_reject_invalid_headers_before_reading_the_body() {
        let deadline = ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap();
        let manifest = ReadRequest::Manifest([1; 32]);
        let chunk = ReadRequest::Chunk {
            manifest: [1; 32],
            digest: [2; 32],
        };
        let bucket = RESPONSE_BUCKET;
        let manifest_limit = sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES;
        assert!(manifest.permits_size(manifest_limit));
        assert!(chunk.permits_size(MAX_READ_BYTES));
        for (request, size, limit, expected) in [
            (manifest, manifest_limit + 1, MAX_READ_BYTES, None),
            (manifest, bucket + 1, bucket + 1, None),
            (chunk, MAX_READ_BYTES + 1, usize::MAX, None),
            (chunk, 0, bucket, None),
            (chunk, bucket - 1, bucket, Some(bucket)),
            (chunk, bucket, bucket, Some(bucket - 1)),
            (chunk, bucket + 1, bucket + 1, Some(bucket + 1)),
        ] {
            let mut wire = (size as u32).to_be_bytes().to_vec();
            wire.push(42);
            let mut stream = wire.as_slice();
            let error = read_response(&mut stream, request, limit, expected, deadline)
                .await
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(stream, &[42]);
        }
    }

    #[tokio::test]
    async fn response_requires_exact_padding_digest_and_eof() {
        let deadline = ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap();
        let request = ReadRequest::Chunk {
            manifest: [1; 32],
            digest: *blake3::hash(b"x").as_bytes(),
        };
        let mut wire = 1_u32.to_be_bytes().to_vec();
        wire.push(b'x');
        wire.resize(4 + RESPONSE_BUCKET, 0);
        let read = async |bytes: &[u8]| {
            let mut stream = bytes;
            read_response(&mut stream, request, RESPONSE_BUCKET, Some(1), deadline).await
        };
        assert_eq!(read(&wire).await.unwrap(), b"x");
        assert!(read(&wire[..wire.len() - 1]).await.is_err());
        wire[4] ^= 1;
        assert!(read(&wire).await.is_err());
        wire[4] ^= 1;
        wire[5] = 1;
        assert!(read(&wire).await.is_err());
        wire[5] = 0;
        wire.push(0);
        assert!(read(&wire).await.is_err());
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
        let digest = *blake3::hash(b"public").as_bytes();
        for request in [
            ReadRequest::Manifest(digest),
            ReadRequest::Chunk {
                manifest: [4; 32],
                digest,
            },
        ] {
            let mut frame = request.encode_frame().unwrap();
            assert_eq!(frame.len(), REQUEST_BYTES);
            assert_eq!(ReadRequest::decode_frame(&frame).unwrap(), request);
            assert!(request.matches(b"public"));
            assert!(!request.matches(b"substitution"));
            assert_eq!(format!("{request:?}"), "ReadRequest([redacted])");
            frame[REQUEST_BYTES - 1] = 1;
            assert!(ReadRequest::decode_frame(&frame).is_err());
            frame[..2].fill(0xff);
            assert!(ReadRequest::decode_frame(&frame).is_err());
        }
    }
}
