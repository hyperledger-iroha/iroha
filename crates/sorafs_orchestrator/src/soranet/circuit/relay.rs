//! One relay's private-read service: identity, installed directories and streams.
use super::{admission::Tickets, *};
use iroha_crypto::{KeyPair, soranet::replay::ReplayLedgerLimits};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{Semaphore, watch},
    time::timeout,
};

// A flight is under 8 KiB and its sender has already done all its work.
// A silent peer must not hold a stream slot for a complete circuit lifetime.
const FLIGHT_TIMEOUT: Duration = Duration::from_secs(10);

/// A relay's long-term keys and its exclusive durable ticket ledger. Keep this
/// handle alive across streams and directory rotations.
///
/// The newest installed directory decides which roles the relay may serve. The
/// directly preceding one is honored for a single circuit lifetime, so clients
/// that have not yet seen the rotation can finish.
pub struct ReadRelay {
    id: RelayId,
    ed25519: Arc<KeyPair>,
    mldsa: Arc<KeyPair>,
    streams: Semaphore,
    tickets: Tickets,
    installed: Mutex<Installed>,
}

#[derive(Default)]
struct Installed {
    epoch: u64,
    commitment: [u8; 32],
    head: Option<Generation>,
    previous: Option<(Generation, Instant)>,
}

struct Generation {
    chain: Arc<DirectoryChain>,
    signer: RelayAuthenticationSignerV1,
    // Dropping the generation ends every circuit it admitted.
    live: watch::Sender<()>,
}

/// Resource limits of one relay's private-read service.
#[derive(Clone, Copy, Debug)]
pub struct ReadRelayLimits {
    /// Concurrent streams, from their first byte to their last.
    pub streams: NonZeroUsize,
    /// Concurrent Argon2 verifications. Each may use the approved memory cost.
    pub verifications: NonZeroUsize,
    /// Capacity and retention of the durable ticket ledger.
    pub ledger: ReplayLedgerLimits,
}

/// Everything a client sends before a relay must answer: role, ticket and hello.
struct Flight {
    role: Hop,
    ticket: zeroize::Zeroizing<[u8; pow::TICKET_LEN]>,
    hello: Vec<u8>,
}
impl Flight {
    async fn read(stream: &mut Tunnel) -> io::Result<Self> {
        let role = Hop::from_flag(stream.read_u8().await?).ok_or_else(refused)?;
        if usize::from(stream.read_u16().await?) != pow::TICKET_LEN {
            return Err(refused());
        }
        let mut ticket = zeroize::Zeroizing::new([0; pow::TICKET_LEN]);
        stream.read_exact(&mut ticket[..]).await?;
        let hello = read_frame(stream, MAX_HELLO).await?;
        Ok(Self {
            role,
            ticket,
            hello,
        })
    }

    // Only the relay it was built for can check a ticket or hello.
    async fn forward(&self, stream: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        stream.write_u8(self.role.flag()).await?;
        write_frame(stream, &self.ticket[..]).await?;
        write_frame(stream, &self.hello).await
    }
}

// The directory a flight was built for, and the newest one when it differs.
struct Admission {
    chain: Arc<DirectoryChain>,
    newest: Option<Arc<DirectoryChain>>,
    target: Target,
    signer: RelayAuthenticationSignerV1,
    until: Option<Instant>,
}
impl Admission {
    fn next_hop(&self, relay: &RelayId, role: Hop, id: RelayId) -> io::Result<Target> {
        let target = self.chain.target(id, role)?;
        let permitted = |chain: &DirectoryChain| chain.directory().independent(&id, &[*relay]);
        let withdrawn = self.newest.as_ref().is_some_and(|newest| {
            newest.target(id, role).is_err()
                || !newest.upholds(&self.chain, &id)
                || !permitted(newest)
        });
        if withdrawn || !permitted(&self.chain) {
            return Err(refused());
        }
        Ok(target)
    }
}

impl ReadRelay {
    /// Enroll a new relay profile in an owner-private directory. It serves
    /// nothing until a directory is installed.
    ///
    /// # Errors
    /// Refuses an occupied ledger, unsafe storage, invalid limits or keys that
    /// are not an Ed25519 and ML-DSA-65 pair. The path must be absolute.
    pub fn create(
        ed25519: Arc<KeyPair>,
        mldsa: Arc<KeyPair>,
        path: &Path,
        limits: ReadRelayLimits,
    ) -> io::Result<Self> {
        Self::open(ed25519, mldsa, path, limits, true)
    }

    /// Reopen a relay profile without recreating lost ticket history.
    ///
    /// # Errors
    /// Refuses missing, busy, corrupt or foreign ledgers and invalid limits.
    pub fn resume(
        ed25519: Arc<KeyPair>,
        mldsa: Arc<KeyPair>,
        path: &Path,
        limits: ReadRelayLimits,
    ) -> io::Result<Self> {
        Self::open(ed25519, mldsa, path, limits, false)
    }

    fn open(
        ed25519: Arc<KeyPair>,
        mldsa: Arc<KeyPair>,
        path: &Path,
        limits: ReadRelayLimits,
        create: bool,
    ) -> io::Result<Self> {
        let streams = limits.streams.get();
        if streams > Semaphore::MAX_PERMITS || streams > limits.ledger.max_entries {
            return Err(refused());
        }
        // Validate both algorithms before touching the ledger.
        RelayAuthenticationSignerV1::try_new(Arc::clone(&ed25519), Arc::clone(&mldsa), [1; 32])
            .map_err(|_| refused())?;
        let (_, key) = ed25519.public_key().try_to_bytes().map_err(|_| refused())?;
        let id: RelayId = key.try_into().map_err(|_| refused())?;
        Ok(Self {
            id,
            tickets: Tickets::open(&id, path, limits.ledger, limits.verifications, create)?,
            ed25519,
            mldsa,
            streams: Semaphore::new(streams),
            installed: Mutex::default(),
        })
    }

    /// How far the latest time that the ticket ledger has seen lies ahead of the clock. The ledger
    /// refuses every ticket that expires before that time.
    ///
    /// # Errors
    /// Fails without a usable clock or ledger.
    pub fn ticket_clock_lead(&self) -> io::Result<Duration> {
        self.tickets.clock_lead()
    }

    /// Tickets that were refused because the ledger is full or cannot be used.
    pub fn ticket_faults(&self) -> u64 {
        self.tickets.faults()
    }

    /// Certified identity of this relay.
    pub fn id(&self) -> &RelayId {
        &self.id
    }

    /// Install a newer authenticated directory, or a fresh proof of the current
    /// one. Returns whether it authorizes this relay for any role.
    ///
    /// Circuits of the preceding directory may finish within one lifetime. They
    /// end at once when the new directory withdraws this relay, its keys or its
    /// issuer, when a publication was skipped, or when this call fails.
    ///
    /// # Errors
    /// Refuses rollback without changing the installed directory. Otherwise an
    /// error leaves the relay serving nothing: `PermissionDenied` when the
    /// certificate names other keys, `InvalidInput` when the ledger cannot
    /// retain tickets for the complete approved window.
    pub fn install(&self, chain: Arc<DirectoryChain>) -> io::Result<bool> {
        let mut installed = self.installed.lock().map_err(|_| refused())?;
        let same = chain.commitment() == installed.commitment;
        if chain.epoch() < installed.epoch || (chain.epoch() == installed.epoch && !same) {
            return Err(refused());
        }
        if same && let Some(head) = &mut installed.head {
            head.chain = chain;
            return Ok(true);
        }
        let replaced = std::mem::take(&mut *installed);
        installed.epoch = chain.epoch();
        installed.commitment = chain.commitment();
        installed.head = self.generation(&chain)?;
        if installed.head.is_none() {
            return Ok(false);
        }
        installed.previous = replaced
            .head
            .filter(|old| chain.succeeds(&old.chain) && chain.upholds(&old.chain, &self.id))
            .map(|old| (old, Instant::now() + MAX_LIFETIME));
        Ok(true)
    }

    // Hold every verification slot until the returned permit is dropped.
    #[cfg(test)]
    pub(in crate::soranet) fn occupy_verifiers(&self) -> tokio::sync::OwnedSemaphorePermit {
        self.tickets.occupy_verifiers()
    }

    /// Stop admitting circuits and end those in progress.
    pub fn suspend(&self) {
        if let Ok(mut installed) = self.installed.lock() {
            installed.head = None;
            installed.previous = None;
        }
    }

    fn generation(&self, chain: &Arc<DirectoryChain>) -> io::Result<Option<Generation>> {
        let policy = chain.read_puzzle().map_err(|_| refused())?;
        if self.tickets.ttl < policy.max_future_skew() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private-read ledger TTL is shorter than the approved maximum future skew",
            ));
        }
        let Some(relay) = chain
            .directory()
            .entries()
            .iter()
            .find(|relay| relay.relay_id == self.id)
            .filter(|relay| Hop::ALL.iter().any(|hop| hop.permits(relay)))
        else {
            return Ok(None);
        };
        let bundle = relay.certificate().ok_or_else(refused)?;
        let digest = sha256(bundle.try_to_cbor().map_err(|_| refused())?);
        let signer = RelayAuthenticationSignerV1::try_new(
            Arc::clone(&self.ed25519),
            Arc::clone(&self.mldsa),
            digest,
        )
        .map_err(|_| refused())?;
        if certified_verifier(&bundle.certificate, digest)? != signer.verifier() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Some(Generation {
            chain: Arc::clone(chain),
            signer,
            live: watch::channel(()).0,
        }))
    }

    // Match the flight to an installed directory. The hello commits to the head,
    // this relay and the claimed role, so a mismatch cannot be attributed to a
    // different role or publication later.
    fn admit(&self, flight: &Flight) -> io::Result<(Admission, watch::Receiver<()>)> {
        let hello = handshake::inspect_client_hello(&flight.hello).map_err(|_| refused())?;
        let installed = self.installed.lock().map_err(|_| refused())?;
        let head = installed.head.as_ref().ok_or_else(refused)?;
        let current = head.chain.target(self.id, flight.role)?;
        let matches = |target: &Target| {
            hello.resume_hash() == Some(&target.binding[..])
                && hello.client_capabilities() == target.client
        };
        if matches(&current) {
            let admission = Admission {
                chain: Arc::clone(&head.chain),
                newest: None,
                target: current,
                signer: head.signer.clone(),
                until: None,
            };
            return Ok((admission, head.live.subscribe()));
        }
        let (old, until) = installed.previous.as_ref().ok_or_else(refused)?;
        check_deadline(*until)?;
        let target = old.chain.target(self.id, flight.role)?;
        if !matches(&target) {
            return Err(refused());
        }
        let admission = Admission {
            chain: Arc::clone(&old.chain),
            newest: Some(Arc::clone(&head.chain)),
            target,
            signer: old.signer.clone(),
            until: Some(*until),
        };
        Ok((admission, old.live.subscribe()))
    }

    /// Serve one already admitted stream in the role named by its first byte.
    /// The connector can only be asked for the next certified relay. The exit
    /// reader selects an operator-approved [`PublicReadSource`] and returns its
    /// request-bound [`AuthorizedRead`]. Ticket verification and durable
    /// consumption precede the relay handshake response. Outer transports still
    /// enforce endpoint authentication, peer quotas and transport-level limits
    /// before handing off a stream.
    ///
    /// # Errors
    /// Rejects identity, role, handshake, directory, read and integrity
    /// failures. Returns `WouldBlock` without queueing when all slots are used.
    pub async fn serve<S, F, U, T, R, V>(&self, stream: S, connect: F, read: R) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<T>>,
        T: AsyncRead + AsyncWrite + Send + Unpin,
        R: FnOnce(ReadRequest) -> V,
        V: Future<Output = io::Result<AuthorizedRead>>,
    {
        self.serve_with(stream, |_| (), connect, read).await
    }

    /// [`Self::serve`] that also reports the role of the circuit as soon as its
    /// ticket is verified and spent. A transport can then lift the limits it
    /// keeps for peers that have paid nothing.
    ///
    /// # Errors
    /// As [`Self::serve`].
    pub async fn serve_with<S, A, F, U, T, R, V>(
        &self,
        stream: S,
        accepted: A,
        connect: F,
        read: R,
    ) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
        A: FnOnce(Hop),
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<T>>,
        T: AsyncRead + AsyncWrite + Send + Unpin,
        R: FnOnce(ReadRequest) -> V,
        V: Future<Output = io::Result<AuthorizedRead>>,
    {
        let _slot = self
            .streams
            .try_acquire()
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
        let start = Instant::now();
        let mut stream: Tunnel = Box::new(stream);
        let flight = timeout_at(start + FLIGHT_TIMEOUT, Flight::read(&mut stream)).await??;
        let (admission, mut live) = self.admit(&flight)?;
        let cutoff = start + MAX_LIFETIME;
        let cutoff = admission.until.map_or(cutoff, |until| until.min(cutoff));
        let deadline = ReadDeadline::new(admission.target.expires, cutoff)?;
        tokio::select! {
            biased;
            // Nothing is ever sent. The channel closes with its generation.
            _ = live.changed() => Err(refused()),
            result = timeout_at(
                deadline.at,
                self.exchange(admission, flight, stream, deadline, (accepted, connect, read)),
            ) => result?,
        }
    }

    async fn exchange<A, F, U, T, R, V>(
        &self,
        admission: Admission,
        flight: Flight,
        mut stream: Tunnel,
        deadline: ReadDeadline,
        (accepted, connect, read): (A, F, R),
    ) -> io::Result<()>
    where
        A: FnOnce(Hop),
        F: FnOnce(RelayTarget) -> U,
        U: Future<Output = io::Result<T>>,
        T: AsyncRead + AsyncWrite + Send + Unpin,
        R: FnOnce(ReadRequest) -> V,
        V: Future<Output = io::Result<AuthorizedRead>>,
    {
        let Flight {
            role,
            ticket,
            hello,
        } = flight;
        let ticket = pow::Ticket::parse(&ticket[..]).map_err(|_| refused())?;
        let (response, session) = self
            .tickets
            .authenticate(
                admission.target.clone(),
                admission.signer.clone(),
                ticket,
                hello,
                deadline,
            )
            .await?;
        accepted(role);
        deadline.check()?;
        write_frame(&mut deadline.writer(&mut stream), &response).await?;
        let mut inbound = protect(stream, session, RecordEndpoint::Relay)?;
        deadline.check()?;
        let Some(next) = role.next() else {
            return answer(inbound, deadline, read).await;
        };
        // The client sends the next relay and its complete flight without waiting.
        // Dial only when both have arrived, so that a silent client occupies this
        // relay and never the next one.
        let (target, onward) = timeout(FLIGHT_TIMEOUT, async {
            let mut id = [0; 32];
            inbound.read_exact(&mut id).await?;
            let target = admission.next_hop(&self.id, next, id)?;
            let onward = Flight::read(&mut inbound).await?;
            if onward.role != next {
                return Err(refused());
            }
            Ok((target, onward))
        })
        .await??;
        let deadline = ReadDeadline::new(target.expires.min(deadline.expires), deadline.at)?;
        timeout_at(deadline.at, async {
            deadline.check()?;
            let mut outbound = connect(target.destination(deadline)).await?;
            deadline.check()?;
            onward.forward(&mut deadline.writer(&mut outbound)).await?;
            // Propagate each FIN independently. The uplink completes
            // first, while the client is still waiting for the reply.
            let (client_r, client_w) = tokio::io::split(inbound);
            let (peer_r, peer_w) = tokio::io::split(outbound);
            tokio::try_join!(
                forward_bounded(client_r, peer_w, 128 * 1024, deadline),
                forward_bounded(peer_r, client_w, (MAX_READ_BYTES * 2) as u64, deadline)
            )?;
            deadline.check()
        })
        .await?
    }
}

// The exit confirms the complete path, then answers exactly one request.
async fn answer<R, V>(mut inbound: Tunnel, deadline: ReadDeadline, read: R) -> io::Result<()>
where
    R: FnOnce(ReadRequest) -> V,
    V: Future<Output = io::Result<AuthorizedRead>>,
{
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
