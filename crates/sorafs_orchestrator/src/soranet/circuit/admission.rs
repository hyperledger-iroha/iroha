//! Transcript-bound puzzle admission for single-use private reads.
use super::*;
use iroha_crypto::soranet::{
    pow,
    puzzle::{self, ChallengeBinding},
    replay::{PersistentReplayLedger, ReplayInsertStatus, ReplayLedgerLimits},
};
use std::{num::NonZeroU32, path::Path, sync::Arc};
use tokio::sync::{Mutex, Semaphore, oneshot};

// Bound process-wide Argon2 work, including jobs completing after timeout.
// Client searches must never crowd out relay verification on the same host.
static MINT_WORK: Semaphore = Semaphore::const_new(2);
static VERIFY_WORK: Semaphore = Semaphore::const_new(2);

/// Network-approved cost and expiry policy for all three private-read hops.
/// Each field is committed by the directory head.
#[derive(Clone, Copy, Debug, NoritoSerialize, NoritoDeserialize)]
pub struct ReadPuzzle {
    /// Argon2 memory cost per evaluation, in KiB.
    pub memory_kib: u32,
    /// Argon2 iteration count.
    pub time_cost: u32,
    /// Argon2 parallelism.
    pub lanes: u32,
    /// Required leading zero bits.
    pub difficulty: u8,
    /// Minimum remaining ticket lifetime, in seconds.
    pub min_ttl_secs: u32,
    /// Maximum accepted future expiry, in seconds.
    pub max_future_skew_secs: u32,
}

impl ReadPuzzle {
    pub(in crate::soranet) fn parameters(self) -> Result<puzzle::Parameters, DirectoryError> {
        let cost = |value| NonZeroU32::new(value).ok_or(DirectoryError::Policy);
        puzzle::Parameters::try_new(
            cost(self.memory_kib)?,
            cost(self.time_cost)?,
            cost(self.lanes)?,
            self.difficulty,
            Duration::from_secs(self.max_future_skew_secs.into()),
            Duration::from_secs(self.min_ttl_secs.into()),
        )
        .map_err(|_| DirectoryError::Policy)
    }
}

fn now_ms() -> io::Result<u64> {
    now()?.as_millis().try_into().map_err(|_| refused())
}

// The generic relay and this profile have separate ledgers. A proof for
// one must never be redeemable on the other, even with an identical hello.
fn admission_transcript(hello: &[u8]) -> [u8; 32] {
    blake3::derive_key(
        "iroha.soranet.private.read.admission.v1",
        &pow::derive_admission_transcript(hello),
    )
}

/// One relay identity and its exclusive durable ticket ledger. Keep this
/// handle alive across streams. Each process also limits concurrent Argon2 jobs.
/// The ledger's maximum TTL must cover the current directory's entire
/// private-read ticket window, including after a directory rotation.
pub struct ReadRelay<'a> {
    pub(super) signer: &'a RelayAuthenticationSignerV1,
    pub(super) id: RelayId,
    pub(super) streams: Semaphore,
    pub(super) ledger_ttl: Duration,
    ledger: Arc<Mutex<PersistentReplayLedger>>,
}

impl<'a> ReadRelay<'a> {
    /// Enroll a new relay profile in an owner-private directory.
    ///
    /// # Errors
    /// Refuses an occupied ledger, unsafe storage, invalid limits or a missing
    /// canonical relay identity. The path must be absolute.
    pub fn create(
        signer: &'a RelayAuthenticationSignerV1,
        path: &Path,
        limits: ReplayLedgerLimits,
        streams: NonZeroUsize,
    ) -> io::Result<Self> {
        Self::open(signer, path, limits, streams, true)
    }

    /// Reopen a relay profile without recreating lost ticket history.
    ///
    /// # Errors
    /// Refuses missing, busy, corrupt or foreign ledgers and invalid limits.
    pub fn resume(
        signer: &'a RelayAuthenticationSignerV1,
        path: &Path,
        limits: ReplayLedgerLimits,
        streams: NonZeroUsize,
    ) -> io::Result<Self> {
        Self::open(signer, path, limits, streams, false)
    }

    fn open(
        signer: &'a RelayAuthenticationSignerV1,
        path: &Path,
        limits: ReplayLedgerLimits,
        streams: NonZeroUsize,
        create: bool,
    ) -> io::Result<Self> {
        if streams.get() > Semaphore::MAX_PERMITS || streams.get() > limits.max_entries {
            return Err(refused());
        }
        let (_, key) = signer
            .ed25519_public_key()
            .try_to_bytes()
            .map_err(|_| refused())?;
        let id: RelayId = key.try_into().map_err(|_| refused())?;
        // Retain the same namespace through certificate and head rotations.
        let namespace = blake3::derive_key("iroha.soranet.private.read.tickets.v1", &id);
        let ledger = if create {
            PersistentReplayLedger::create_new(path, &namespace, limits, now_ms()?)
        } else {
            PersistentReplayLedger::open_existing(path, &namespace, limits, now_ms()?)
        }
        .map_err(io::Error::other)?;
        Ok(Self {
            signer,
            id,
            ledger_ttl: Duration::from_millis(limits.max_ttl_ms),
            ledger: Arc::new(Mutex::new(ledger)),
            streams: Semaphore::new(streams.get()),
        })
    }

    // Hold the exclusive per-relay reservation from preflight through durable
    // insertion. A replay racing the original cannot trigger a second Argon2 job.
    pub(super) async fn authenticate(
        &self,
        target: Target,
        ticket: pow::Ticket,
        hello: Vec<u8>,
        deadline: ReadDeadline,
    ) -> io::Result<(Vec<u8>, handshake::SessionSecrets)> {
        let transcript = admission_transcript(&hello);
        let relay = self.id;
        let signer = self.signer.clone();
        let fingerprint = ticket.revocation_fingerprint();
        let expiry = ticket.expires_at.checked_mul(1000).ok_or_else(refused)?;
        let mut ledger = Arc::clone(&self.ledger).lock_owned().await;
        deadline.check()?;
        if ledger.preflight(&fingerprint, expiry, now_ms()?) != ReplayInsertStatus::Accepted {
            return Err(refused());
        }
        let permit = VERIFY_WORK.acquire().await.map_err(|_| refused())?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            deadline.check()?;
            let params = target.params()?;
            let binding = ChallengeBinding::new(&target.descriptor_commit, &relay, &transcript);
            puzzle::verify(&ticket, &binding, &target.puzzle).map_err(|_| refused())?;
            deadline.check()?;
            if ledger
                .insert(fingerprint, expiry, now_ms()?)
                .map_err(|_| refused())?
                != ReplayInsertStatus::Accepted
            {
                return Err(refused());
            }
            drop(ledger);
            deadline.check()?;
            handshake::process_client_hello(&hello, &params, &signer, &mut SysRng)
                .map_err(|_| refused())
        })
        .await
        .map_err(|_| refused())?
    }
}

pub(super) struct Opening {
    pub(super) hello: Vec<u8>,
    pub(super) state: handshake::ClientState,
    pub(super) ticket: pow::Ticket,
}

impl Opening {
    pub(super) fn check_window(&self, policy: puzzle::Parameters, at: Duration) -> io::Result<()> {
        let ttl = Duration::from_secs(self.ticket.expires_at)
            .checked_sub(at)
            .ok_or_else(refused)?;
        if !(policy.min_ticket_ttl()..=policy.max_future_skew()).contains(&ttl) {
            return Err(refused());
        }
        Ok(())
    }
}

impl Target {
    /// Complete expensive proof work before opening any transport. Dropping
    /// the async receiver cancels the search after the current evaluation.
    pub(super) async fn prepare(&self, deadline: ReadDeadline) -> io::Result<Opening> {
        let permit = MINT_WORK.acquire().await.map_err(|_| refused())?;
        deadline.check()?;
        let params = self.params()?;
        let descriptor = self.descriptor_commit;
        let (hello, state) =
            handshake::build_client_hello(&params, &mut SysRng).map_err(|_| refused())?;
        let relay = self.relay_id;
        let transcript = admission_transcript(&hello);
        let policy = self.puzzle;
        let ttl = policy
            .max_future_skew()
            .min(policy.min_ticket_ttl() + MAX_LIFETIME + Duration::from_secs(1));
        let (cancel, owner) = oneshot::channel::<()>();
        let ticket = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let binding = ChallengeBinding::new(&descriptor, &relay, &transcript);
            puzzle::mint_ticket_while(&policy, &binding, ttl, &mut SysRng, || {
                !cancel.is_closed() && deadline.check().is_ok()
            })
        })
        .await
        .map_err(|_| refused())?;
        drop(owner);
        deadline.check()?;
        Ok(Opening {
            hello,
            state,
            ticket: ticket.map_err(|_| refused())?,
        })
    }
}
