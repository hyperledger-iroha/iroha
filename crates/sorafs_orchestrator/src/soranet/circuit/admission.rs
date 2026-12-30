//! Transcript-bound puzzle admission for single-use private reads.
use super::*;
use iroha_crypto::soranet::{
    pow,
    puzzle::{self, ChallengeBinding},
    replay::{PersistentReplayLedger, ReplayInsertStatus, ReplayLedgerLimits},
};
use std::{
    num::NonZeroU32,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Semaphore, oneshot};

// One search for each hop of one circuit. Every job may hold the full governed
// memory cost, including a job finishing its evaluation after cancellation.
static MINT_WORK: Semaphore = Semaphore::const_new(3);

/// Longest time a client may search for the three tickets of one circuit.
/// The search precedes the first dial and is not part of the circuit lifetime.
pub(super) const MINT_BUDGET: Duration = Duration::from_secs(120);
// A ticket solved first waits for the other two and then for circuit setup.
const TICKET_USE: Duration = Duration::from_secs(MINT_BUDGET.as_secs() + 31);
// The relay's clock may run this far behind the client's.
const CLOCK_TOLERANCE: Duration = Duration::from_secs(30);
/// Largest ticket lifetime a directory may approve. A replay ledger that retains
/// this window accommodates every later directory.
pub const MAX_TICKET_TTL: Duration = Duration::from_secs(900);
// KiB filled by one evaluation, and by the expected search for one ticket. The
// second bound equals 64 MiB, two passes and six leading zero bits.
const MAX_EVALUATION_KIB: u64 = 2 * 64 * 1024;
const MAX_SEARCH_KIB: u64 = MAX_EVALUATION_KIB << 6;

/// Network-approved cost and expiry policy for all three private-read hops.
/// Each field is committed by the directory head.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    NoritoSerialize,
    NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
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
    /// Validate the policy and refuse costs or windows under which a complying
    /// client could not finish three tickets, open a circuit and read.
    pub(in crate::soranet) fn parameters(self) -> Result<puzzle::Parameters, DirectoryError> {
        let cost = |value| NonZeroU32::new(value).ok_or(DirectoryError::Policy);
        let policy = puzzle::Parameters::try_new(
            cost(self.memory_kib)?,
            cost(self.time_cost)?,
            cost(self.lanes)?,
            self.difficulty,
            Duration::from_secs(self.max_future_skew_secs.into()),
            Duration::from_secs(self.min_ttl_secs.into()),
        )
        .map_err(|_| DirectoryError::Policy)?;
        let evaluation = u64::from(self.memory_kib) * u64::from(self.time_cost);
        if evaluation > MAX_EVALUATION_KIB
            || evaluation << self.difficulty > MAX_SEARCH_KIB
            || policy.max_future_skew() > MAX_TICKET_TTL
            || policy.max_future_skew() < policy.min_ticket_ttl() + TICKET_USE + CLOCK_TOLERANCE
        {
            return Err(DirectoryError::Policy);
        }
        Ok(policy)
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

type TicketId = [u8; 32];

/// Durably spent tickets and those being verified. Argon2 runs without the
/// ledger lock, so one slow or hostile ticket does not delay the others.
#[derive(Clone)]
pub(super) struct Tickets {
    ledger: Arc<Mutex<PersistentReplayLedger>>,
    pending: Arc<Mutex<HashSet<TicketId>>>,
    verify: Arc<Semaphore>,
    faults: Arc<AtomicU64>,
    pub(super) ttl: Duration,
}

// Exclusive claim on one ticket from its arrival until it is spent or refused.
struct Claim {
    pending: Arc<Mutex<HashSet<TicketId>>>,
    id: TicketId,
}
impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&self.id);
        }
    }
}

impl Tickets {
    pub(super) fn open(
        relay: &RelayId,
        path: &Path,
        limits: ReplayLedgerLimits,
        verifications: NonZeroUsize,
        create: bool,
    ) -> io::Result<Self> {
        if verifications.get() > Semaphore::MAX_PERMITS {
            return Err(refused());
        }
        // Retain the same namespace through certificate and head rotations.
        let namespace = blake3::derive_key("iroha.soranet.private.read.tickets.v1", relay);
        let ledger = if create {
            PersistentReplayLedger::create_new(path, &namespace, limits, now_ms()?)
        } else {
            PersistentReplayLedger::open_existing(path, &namespace, limits, now_ms()?)
        }
        .map_err(io::Error::other)?;
        Ok(Self {
            ledger: Arc::new(Mutex::new(ledger)),
            pending: Arc::default(),
            verify: Arc::new(Semaphore::new(verifications.get())),
            faults: Arc::default(),
            ttl: Duration::from_millis(limits.max_ttl_ms),
        })
    }

    /// How far the latest time that the ledger has seen lies ahead of the clock. It refuses every
    /// ticket that expires before that time.
    pub(super) fn clock_lead(&self) -> io::Result<Duration> {
        let ledger = self.ledger.lock().map_err(|_| refused())?;
        Ok(Duration::from_millis(ledger.clock_lead_ms(now_ms()?)))
    }

    /// Tickets that were refused because the ledger is full or cannot be used.
    pub(super) fn faults(&self) -> u64 {
        self.faults.load(Ordering::Relaxed)
    }

    // The peer learns no difference to a bad ticket, but the operator has to know.
    fn fault(&self) -> io::Error {
        self.faults.fetch_add(1, Ordering::Relaxed);
        refused()
    }

    #[cfg(test)]
    pub(super) fn occupy_verifiers(&self) -> tokio::sync::OwnedSemaphorePermit {
        let free = u32::try_from(self.verify.available_permits()).unwrap();
        Arc::clone(&self.verify)
            .try_acquire_many_owned(free)
            .unwrap()
    }

    fn claim(&self, id: TicketId) -> io::Result<Claim> {
        if !self.pending.lock().map_err(|_| refused())?.insert(id) {
            return Err(refused());
        }
        Ok(Claim {
            pending: Arc::clone(&self.pending),
            id,
        })
    }

    // Check custody and capacity before the expensive proof. Durable insertion
    // follows a valid proof and precedes any signed response.
    fn redeem(
        &self,
        claim: &Claim,
        expires_at_ms: u64,
        verify: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let accepted = |status| match status {
            ReplayInsertStatus::Accepted => Ok(()),
            // Also the answer of a ledger that has lost its file.
            ReplayInsertStatus::Capacity => Err(self.fault()),
            _ => Err(refused()),
        };
        let now = now_ms()?;
        accepted(self.ledger.lock().map_err(|_| self.fault())?.preflight(
            &claim.id,
            expires_at_ms,
            now,
        ))?;
        verify()?;
        let now = now_ms()?;
        accepted(
            self.ledger
                .lock()
                .map_err(|_| self.fault())?
                .insert(claim.id, expires_at_ms, now)
                .map_err(|_| self.fault())?,
        )
    }

    /// Spend one ticket and answer its hello. Dropping the caller cannot return
    /// a ticket or worker permit before the blocking job ends.
    pub(super) async fn authenticate(
        &self,
        target: Target,
        signer: RelayAuthenticationSignerV1,
        ticket: pow::Ticket,
        hello: Vec<u8>,
        deadline: ReadDeadline,
    ) -> io::Result<(Vec<u8>, handshake::SessionSecrets)> {
        let expires_at_ms = ticket.expires_at.checked_mul(1000).ok_or_else(refused)?;
        let claim = self.claim(ticket.revocation_fingerprint())?;
        // Wait instead of refusing. The sender has already solved its puzzle, and
        // the circuit deadline of the caller bounds the wait.
        let permit = Arc::clone(&self.verify)
            .acquire_owned()
            .await
            .map_err(|_| refused())?;
        let tickets = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            deadline.check()?;
            let params = target.params()?;
            let transcript = admission_transcript(&hello);
            let binding =
                ChallengeBinding::new(&target.descriptor_commit, &target.relay_id, &transcript);
            tickets.redeem(&claim, expires_at_ms, || {
                puzzle::verify(&ticket, &binding, &target.puzzle).map_err(|_| refused())?;
                deadline.check()
            })?;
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
        let ttl = policy.min_ticket_ttl() + TICKET_USE;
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

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: ReadPuzzle = ReadPuzzle {
        memory_kib: 64 * 1024,
        time_cost: 2,
        lanes: 1,
        difficulty: 6,
        min_ttl_secs: 30,
        max_future_skew_secs: 300,
    };

    #[test]
    fn puzzle_policy_must_leave_time_to_solve_three_tickets_and_read() {
        DEFAULT.parameters().unwrap();
        let shortest = 30 + (TICKET_USE + CLOCK_TOLERANCE).as_secs() as u32;
        for (feasible, puzzle) in [
            (
                true,
                ReadPuzzle {
                    max_future_skew_secs: shortest,
                    ..DEFAULT
                },
            ),
            (
                false,
                ReadPuzzle {
                    max_future_skew_secs: shortest - 1,
                    ..DEFAULT
                },
            ),
            (
                true,
                ReadPuzzle {
                    max_future_skew_secs: 900,
                    ..DEFAULT
                },
            ),
            (
                false,
                ReadPuzzle {
                    max_future_skew_secs: 901,
                    ..DEFAULT
                },
            ),
            (
                false,
                ReadPuzzle {
                    difficulty: 7,
                    ..DEFAULT
                },
            ),
            (
                false,
                ReadPuzzle {
                    difficulty: 32,
                    ..DEFAULT
                },
            ),
            (
                true,
                ReadPuzzle {
                    memory_kib: 32 * 1024,
                    difficulty: 7,
                    ..DEFAULT
                },
            ),
            (
                false,
                ReadPuzzle {
                    memory_kib: 128 * 1024,
                    difficulty: 1,
                    ..DEFAULT
                },
            ),
            (
                false,
                ReadPuzzle {
                    memory_kib: 128 * 1024,
                    time_cost: 1,
                    difficulty: 7,
                    ..DEFAULT
                },
            ),
        ] {
            assert_eq!(puzzle.parameters().is_ok(), feasible, "{puzzle:?}");
        }
    }

    #[test]
    fn a_ticket_under_verification_is_exclusive_and_blocks_no_other_ticket() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("tickets.nrt");
        let limits = ReplayLedgerLimits::new(4, 300_000).unwrap();
        let tickets = Tickets::open(&[1; 32], &path, limits, NonZeroUsize::MIN, true).unwrap();
        let expiry = now_ms().unwrap() + 60_000;
        let first = tickets.claim([1; 32]).unwrap();
        tickets
            .redeem(&first, expiry, || {
                assert!(tickets.claim([1; 32]).is_err());
                let other = tickets.claim([2; 32]).unwrap();
                tickets.redeem(&other, expiry, || Ok(()))
            })
            .unwrap();
        drop(first);
        for spent in [[1; 32], [2; 32]] {
            let replay = tickets.claim(spent).unwrap();
            let verify = || panic!("a spent ticket reached verification");
            assert!(tickets.redeem(&replay, expiry, verify).is_err());
        }
        let refused_proof = tickets.claim([3; 32]).unwrap();
        assert!(
            tickets
                .redeem(&refused_proof, expiry, || Err(refused()))
                .is_err()
        );
        tickets.redeem(&refused_proof, expiry, || Ok(())).unwrap();
        assert_eq!(tickets.faults(), 0, "every refusal was due to its ticket");
    }

    #[test]
    fn a_full_or_unusable_ledger_is_a_fault_of_the_relay() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("tickets.nrt");
        let limits = ReplayLedgerLimits::new(2, 300_000).unwrap();
        let tickets = Tickets::open(&[1; 32], &path, limits, NonZeroUsize::MIN, true).unwrap();
        let redeem = |id, lifetime| {
            let claim = tickets.claim([id; 32]).unwrap();
            tickets.redeem(&claim, now_ms().unwrap() + lifetime, || Ok(()))
        };
        redeem(1, 60_000).unwrap();
        redeem(1, 60_000).expect_err("a spent ticket");
        redeem(2, 600_000).expect_err("a ticket that lives too long");
        assert_eq!(tickets.faults(), 0);
        // A backup with hard links does this.
        std::fs::hard_link(&path, root.path().join("backup")).unwrap();
        redeem(2, 60_000).expect_err("the ledger is no longer the file of this relay alone");
        assert_eq!(tickets.faults(), 1);
        redeem(3, 60_000).expect_err("it stays unusable");
        assert_eq!(tickets.faults(), 2);
        drop(tickets);

        let path = path.with_file_name("small.nrt");
        let limits = ReplayLedgerLimits::new(1, 300_000).unwrap();
        let tickets = Tickets::open(&[1; 32], &path, limits, NonZeroUsize::MIN, true).unwrap();
        for (id, faults) in [(1, 0), (2, 1)] {
            let claim = tickets.claim([id; 32]).unwrap();
            let expiry = now_ms().unwrap() + 60_000;
            assert_eq!(tickets.redeem(&claim, expiry, || Ok(())).is_ok(), id == 1);
            assert_eq!(tickets.faults(), faults);
        }
    }
}
