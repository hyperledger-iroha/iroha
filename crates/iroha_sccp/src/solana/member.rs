//! How a committee member answers a request for its signature (`specs/sccp.md` §4.13.6).
//!
//! The member signs only what it read itself. Reads are limited, because anyone may ask and
//! every read costs calls to the operator's endpoints. What has been read never changes: records
//! are immutable and the finalized clock never goes back. Every asker has its own limit, so one of
//! them cannot use up the reads of another.

use core::fmt;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use iroha_crypto::{Algorithm, KeyPair, Signature};

use super::{
    attestation::SolanaCommitteeV1,
    request::{SolanaAttestationRequestV1, SolanaShareV1},
    statement::{SolanaDeploymentRefV1, SolanaRefusal, SolanaStatementContextV1},
};
use crate::v1::committee::KEY_LEN;

/// Accounts that a member remembers, found and missing ones each.
const REMEMBERED: usize = 1_024;
/// How long a member refuses an account that it could not read, without asking again.
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// How long a clock answers for the times before it. Then the member reads it again, because
/// [`CLOCK_WINDOW_SECONDS`] counts from the present clock.
const CLOCK_FRESH: Duration = Duration::from_secs(60);
/// How far behind the finalized clock a clock statement may be. Every earlier time is true as
/// well, so without a limit anyone could ask for millions of different statements.
const CLOCK_WINDOW_SECONDS: u64 = 2 * 60 * 60;
/// Reads that a member starts at most within [`READ_WINDOW`] for each [`SolanaAskerV1`].
const READS_PER_WINDOW: usize = 20;
/// The window of [`READS_PER_WINDOW`].
const READ_WINDOW: Duration = Duration::from_secs(1);

/// Who asks. Each has its own limit of reads. So useless requests of the public stop neither the
/// node's own duty nor the answers to other members, and a faulty member stops only itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SolanaAskerV1 {
    /// The node itself, for its light-client duty.
    Own,
    /// Anyone, through the public route.
    Public,
    /// The member of the current committee with this consensus key.
    Member([u8; KEY_LEN]),
    /// The other registered nodes, together.
    Peer,
}

/// An account as a member read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaAccountV1 {
    /// The program that owns it.
    pub owner: [u8; 32],
    /// Its whole data.
    pub data: Vec<u8>,
}

/// Finalized reads on which at least two endpoints of the member agree.
pub trait SolanaReads {
    /// The immutable account at `address`.
    ///
    /// # Errors
    ///
    /// Says why there is no agreed account.
    fn account(&self, address: &[u8; 32]) -> Result<SolanaAccountV1, String>;

    /// The finalized clock in seconds.
    ///
    /// # Errors
    ///
    /// Says why there is no agreed clock.
    fn clock_seconds(&self) -> Result<u64, String>;
}

impl<R: SolanaReads + ?Sized> SolanaReads for Box<R> {
    fn account(&self, address: &[u8; 32]) -> Result<SolanaAccountV1, String> {
        (**self).account(address)
    }

    fn clock_seconds(&self) -> Result<u64, String> {
        (**self).clock_seconds()
    }
}

/// What the member's State says at the moment of the request.
#[derive(Clone, Copy, Debug)]
pub struct SolanaMemberViewV1<'a> {
    /// The networks that a statement binds.
    pub context: SolanaStatementContextV1,
    /// The current committee.
    pub committee: SolanaCommitteeV1<'a>,
    /// The registered Solana deployments.
    pub deployments: &'a [SolanaDeploymentRefV1],
}

/// Why a member does not sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SolanaMemberError {
    /// The node is no member of the current committee.
    NotMember,
    /// Too many reads were asked for; ask again later.
    Busy,
    /// The account or the clock could not be read.
    Unread(String),
    /// The account is no event record of a registered deployment.
    Refused(SolanaRefusal),
    /// No Solana deployment is registered.
    NoDeployment,
    /// The clock is no positive multiple of ten minutes.
    BadClock,
    /// The finalized clock has not reached the time.
    NotYet {
        /// The finalized clock in seconds.
        finalized: u64,
    },
    /// The finalized clock is far past the time; ask for a later one.
    TooOld {
        /// The finalized clock in seconds.
        finalized: u64,
    },
    /// The node's key could not sign.
    Signing,
}

impl fmt::Display for SolanaMemberError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotMember => {
                formatter.write_str("this node is no member of the current committee")
            }
            Self::Busy => formatter.write_str("too many Solana reads; ask again in a moment"),
            Self::Unread(reason) => write!(formatter, "Solana could not be read: {reason}"),
            Self::Refused(refusal) => refusal.fmt(formatter),
            Self::NoDeployment => formatter.write_str("no Solana deployment is registered"),
            Self::BadClock => formatter.write_str("the requested clock is no whole step"),
            Self::NotYet { finalized } => write!(
                formatter,
                "Solana's finalized clock has only reached {finalized}"
            ),
            Self::TooOld { finalized } => write!(
                formatter,
                "Solana's finalized clock is already at {finalized}; ask for a later time"
            ),
            Self::Signing => formatter.write_str("the consensus key could not sign"),
        }
    }
}

impl std::error::Error for SolanaMemberError {}

/// What the member read before.
#[derive(Debug, Default)]
struct Memory {
    found: BTreeMap<[u8; 32], SolanaAccountV1>,
    found_order: VecDeque<[u8; 32]>,
    unread: BTreeMap<[u8; 32], (Instant, String)>,
    clock: u64,
    clock_read: Option<Instant>,
    clock_unread: Option<(Instant, String)>,
    /// Starts of the reads within the last [`READ_WINDOW`].
    reads: BTreeMap<SolanaAskerV1, VecDeque<Instant>>,
}

impl Memory {
    /// Count a read that starts at `now`, or refuse it.
    fn admit(&mut self, asker: SolanaAskerV1, now: Instant) -> Result<(), SolanaMemberError> {
        self.reads.retain(|_, reads| {
            reads.retain(|start| now.saturating_duration_since(*start) < READ_WINDOW);
            !reads.is_empty()
        });
        let reads = self.reads.entry(asker).or_default();
        if reads.len() >= READS_PER_WINDOW {
            return Err(SolanaMemberError::Busy);
        }
        reads.push_back(now);
        Ok(())
    }

    fn keep(&mut self, address: [u8; 32], account: SolanaAccountV1) {
        self.unread.remove(&address);
        if self.found.insert(address, account).is_none() {
            self.found_order.push_back(address);
        }
        if self.found_order.len() > REMEMBERED
            && let Some(oldest) = self.found_order.pop_front()
        {
            self.found.remove(&oldest);
        }
    }

    fn keep_unread(&mut self, address: [u8; 32], now: Instant, reason: String) {
        self.unread
            .retain(|_, (since, _)| now.saturating_duration_since(*since) < RETRY_AFTER);
        if self.unread.len() < REMEMBERED {
            self.unread.insert(address, (now, reason));
        }
    }
}

/// A committee member that attests Solana events with its consensus key.
#[derive(Debug)]
pub struct SolanaMemberV1<R> {
    reads: R,
    key_pair: KeyPair,
    key: [u8; KEY_LEN],
    memory: Mutex<Memory>,
}

impl<R: SolanaReads> SolanaMemberV1<R> {
    /// A member with the node's consensus key, or `None` when that is no BLS-normal key.
    #[must_use]
    pub fn new(reads: R, key_pair: KeyPair) -> Option<Self> {
        let (algorithm, key) = key_pair.public_key().to_bytes();
        let key = key
            .try_into()
            .ok()
            .filter(|_| algorithm == Algorithm::BlsNormal)?;
        Some(Self {
            reads,
            key_pair,
            key,
            memory: Mutex::default(),
        })
    }

    /// Where this member reads Solana.
    pub const fn reads(&self) -> &R {
        &self.reads
    }

    /// Read what `request` names and return the statement about it. Blocks on the endpoints.
    ///
    /// # Errors
    ///
    /// Any [`SolanaMemberError`] except [`SolanaMemberError::NotMember`]: a node outside the
    /// committee still reads, to collect the shares of the others.
    pub fn statement(
        &self,
        view: &SolanaMemberViewV1<'_>,
        request: &SolanaAttestationRequestV1,
        asker: SolanaAskerV1,
        now: Instant,
    ) -> Result<SolanaStatementV1, SolanaMemberError> {
        if view.deployments.is_empty() {
            return Err(SolanaMemberError::NoDeployment);
        }
        match request {
            SolanaAttestationRequestV1::Record { address } => {
                let account = self.account(address, asker, now)?;
                let mut refusal = SolanaRefusal::OtherOwner;
                for deployment in view.deployments {
                    match deployment.signable(&view.context, &account.owner, &account.data) {
                        Ok(bytes) => {
                            return Ok(SolanaStatementV1 {
                                bytes,
                                account: Some(account),
                            });
                        }
                        Err(SolanaRefusal::OtherOwner) => {}
                        Err(other) => refusal = other,
                    }
                }
                Err(SolanaMemberError::Refused(refusal))
            }
            SolanaAttestationRequestV1::Clock { seconds } => {
                let bytes = view
                    .context
                    .clock(*seconds)
                    .ok_or(SolanaMemberError::BadClock)?;
                let finalized = self.clock(*seconds, asker, now)?;
                if finalized < *seconds {
                    return Err(SolanaMemberError::NotYet { finalized });
                }
                if finalized - *seconds > CLOCK_WINDOW_SECONDS {
                    return Err(SolanaMemberError::TooOld { finalized });
                }
                Ok(SolanaStatementV1 {
                    bytes,
                    account: None,
                })
            }
        }
    }

    /// Sign a statement that this member made itself.
    ///
    /// # Errors
    ///
    /// [`SolanaMemberError::NotMember`] outside the current committee, and
    /// [`SolanaMemberError::Signing`] if the key fails.
    pub fn sign(
        &self,
        view: &SolanaMemberViewV1<'_>,
        statement: &SolanaStatementV1,
    ) -> Result<SolanaShareV1, SolanaMemberError> {
        if view.committee.keys.binary_search(&self.key).is_err() {
            return Err(SolanaMemberError::NotMember);
        }
        Signature::try_new(self.key_pair.private_key(), &statement.bytes)
            .ok()
            .and_then(|signature| signature.payload().try_into().ok())
            .map(|signature| SolanaShareV1 {
                key: self.key,
                signature,
            })
            .ok_or(SolanaMemberError::Signing)
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn account(
        &self,
        address: &[u8; 32],
        asker: SolanaAskerV1,
        now: Instant,
    ) -> Result<SolanaAccountV1, SolanaMemberError> {
        {
            let mut memory = self.memory();
            if let Some(account) = memory.found.get(address) {
                return Ok(account.clone());
            }
            if let Some((since, reason)) = memory.unread.get(address)
                && now.saturating_duration_since(*since) < RETRY_AFTER
            {
                return Err(SolanaMemberError::Unread(reason.clone()));
            }
            memory.admit(asker, now)?;
        }
        // The lock is not held during the read.
        let answer = self.reads.account(address);
        let mut memory = self.memory();
        match answer {
            Ok(account) => {
                memory.keep(*address, account.clone());
                Ok(account)
            }
            Err(reason) => {
                memory.keep_unread(*address, now, reason.clone());
                Err(SolanaMemberError::Unread(reason))
            }
        }
    }

    /// The newest finalized clock that this member knows. It reads again when that is before
    /// `needed` or older than [`CLOCK_FRESH`], and at most once in [`RETRY_AFTER`].
    fn clock(
        &self,
        needed: u64,
        asker: SolanaAskerV1,
        now: Instant,
    ) -> Result<u64, SolanaMemberError> {
        {
            let mut memory = self.memory();
            let within = |at: Instant, time| now.saturating_duration_since(at) < time;
            if memory.clock_read.is_some_and(|read| {
                within(read, RETRY_AFTER) || (memory.clock >= needed && within(read, CLOCK_FRESH))
            }) {
                return Ok(memory.clock);
            }
            if let Some((since, reason)) = &memory.clock_unread
                && within(*since, RETRY_AFTER)
            {
                return Err(SolanaMemberError::Unread(reason.clone()));
            }
            memory.admit(asker, now)?;
        }
        let answer = self.reads.clock_seconds();
        let mut memory = self.memory();
        match answer {
            Ok(seconds) => {
                memory.clock = memory.clock.max(seconds);
                memory.clock_read = Some(now);
                memory.clock_unread = None;
                Ok(memory.clock)
            }
            Err(reason) => {
                memory.clock_unread = Some((now, reason.clone()));
                Err(SolanaMemberError::Unread(reason))
            }
        }
    }
}

/// A statement that a member made from its own reads. Only [`SolanaMemberV1::statement`] makes
/// one, so [`SolanaMemberV1::sign`] cannot be asked to sign other bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaStatementV1 {
    bytes: Vec<u8>,
    account: Option<SolanaAccountV1>,
}

impl SolanaStatementV1 {
    /// The signed bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The account of a record statement.
    #[must_use]
    pub const fn account(&self) -> Option<&SolanaAccountV1> {
        self.account.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::solana::{
        attestation::SolanaSharesV1,
        record::{MINT_MAGIC, SolanaRecordError},
    };

    const CONTEXT: SolanaStatementContextV1 = SolanaStatementContextV1 {
        network_id: [1; 32],
        instance: [2; 32],
        genesis_hash: [3; 32],
    };
    const DEPLOYMENT: SolanaDeploymentRefV1 = SolanaDeploymentRefV1 {
        program: [4; 32],
        route: [5; 32],
    };
    const ADDRESS: [u8; 32] = [6; 32];
    const PUBLIC: SolanaAskerV1 = SolanaAskerV1::Public;
    const RECORD: SolanaAttestationRequestV1 =
        SolanaAttestationRequestV1::Record { address: ADDRESS };

    /// Answers from fields that a test changes, and counts the reads.
    struct Chain {
        account: RefCell<Result<SolanaAccountV1, String>>,
        /// `None` while the endpoints give no clock.
        clock: Cell<Option<u64>>,
        reads: Cell<usize>,
    }

    impl Chain {
        fn new() -> Self {
            Self {
                account: RefCell::new(Ok(record(DEPLOYMENT.program, DEPLOYMENT.route))),
                clock: Cell::new(Some(1_200)),
                reads: Cell::new(0),
            }
        }
    }

    impl SolanaReads for &Chain {
        fn account(&self, _: &[u8; 32]) -> Result<SolanaAccountV1, String> {
            self.reads.set(self.reads.get() + 1);
            self.account.borrow().clone()
        }

        fn clock_seconds(&self) -> Result<u64, String> {
            self.reads.set(self.reads.get() + 1);
            self.clock.get().ok_or_else(|| "no clock".to_owned())
        }
    }

    fn record(owner: [u8; 32], route: [u8; 32]) -> SolanaAccountV1 {
        let fields: [&[u8]; 5] = [
            MINT_MAGIC,
            &route,
            &1_000_u64.to_be_bytes(),
            &7_u64.to_be_bytes(),
            &[8; 32],
        ];
        SolanaAccountV1 {
            owner,
            data: fields.concat(),
        }
    }

    fn pairs() -> Vec<KeyPair> {
        let mut pairs: Vec<_> = (0_u8..4)
            .map(|index| KeyPair::from_seed(vec![b'm', index], Algorithm::BlsNormal))
            .collect();
        pairs.sort_by_key(key);
        pairs
    }

    fn key(pair: &KeyPair) -> [u8; KEY_LEN] {
        pair.public_key().to_bytes().1.try_into().expect("48 bytes")
    }

    fn view(keys: &[[u8; KEY_LEN]]) -> SolanaMemberViewV1<'_> {
        SolanaMemberViewV1 {
            context: CONTEXT,
            committee: SolanaCommitteeV1 {
                generation: 2,
                keys,
            },
            deployments: &[DEPLOYMENT],
        }
    }

    fn member(chain: &Chain) -> SolanaMemberV1<&Chain> {
        SolanaMemberV1::new(chain, pairs().remove(0)).expect("a BLS key")
    }

    #[test]
    fn shares_of_members_make_an_attestation() {
        let chain = Chain::new();
        let pairs = pairs();
        let keys: Vec<_> = pairs.iter().map(key).collect();
        let view = view(&keys);
        for request in [RECORD, SolanaAttestationRequestV1::Clock { seconds: 600 }] {
            let members: Vec<_> = pairs
                .iter()
                .map(|pair| SolanaMemberV1::new(&chain, pair.clone()).expect("a BLS key"))
                .collect();
            let statement = members[0]
                .statement(&view, &request, PUBLIC, Instant::now())
                .expect("a statement");
            let mut shares =
                SolanaSharesV1::new(view.committee, statement.as_bytes()).expect("a committee");
            for member in &members[1..] {
                let own = member
                    .statement(&view, &request, PUBLIC, Instant::now())
                    .expect("a statement");
                assert_eq!(own, statement);
                let share = member.sign(&view, &own).expect("a member");
                shares.add(&share.key, &share.signature).expect("a share");
            }
            let attestation = shares.finish().expect("three shares");
            assert_eq!(
                attestation.verify(&view.committee, statement.as_bytes()),
                Ok(())
            );
        }
    }

    #[test]
    fn an_outsider_reads_but_does_not_sign() {
        let chain = Chain::new();
        let pairs = pairs();
        let keys: Vec<_> = pairs[1..].iter().map(key).collect();
        let member = member(&chain);
        let view = view(&keys);
        let statement = member
            .statement(&view, &RECORD, PUBLIC, Instant::now())
            .expect("a statement");
        assert_eq!(statement.account(), Some(&record([4; 32], [5; 32])));
        assert_eq!(
            member.sign(&view, &statement),
            Err(SolanaMemberError::NotMember)
        );
        let other = KeyPair::from_seed(vec![1], Algorithm::Ed25519);
        assert!(SolanaMemberV1::new(&chain, other).is_none());
    }

    #[test]
    fn only_registered_records_get_a_statement() {
        let chain = Chain::new();
        let ask = |account: SolanaAccountV1| {
            *chain.account.borrow_mut() = Ok(account);
            member(&chain).statement(&view(&[]), &RECORD, PUBLIC, Instant::now())
        };
        assert_eq!(
            ask(record([9; 32], DEPLOYMENT.route)),
            Err(SolanaMemberError::Refused(SolanaRefusal::OtherOwner))
        );
        assert_eq!(
            ask(record(DEPLOYMENT.program, [9; 32])),
            Err(SolanaMemberError::Refused(SolanaRefusal::OtherRoute))
        );
        let mut buffer = record(DEPLOYMENT.program, DEPLOYMENT.route);
        buffer.data[..8].copy_from_slice(b"SCCPBUF1");
        assert_eq!(
            ask(buffer),
            Err(SolanaMemberError::Refused(SolanaRefusal::Record(
                SolanaRecordError::UnknownMagic
            )))
        );
        let none = SolanaMemberViewV1 {
            deployments: &[],
            ..view(&[])
        };
        let reads = chain.reads.get();
        assert_eq!(
            member(&chain).statement(&none, &RECORD, PUBLIC, Instant::now()),
            Err(SolanaMemberError::NoDeployment)
        );
        assert_eq!(chain.reads.get(), reads, "nothing registered, nothing read");
    }

    #[test]
    fn a_second_deployment_is_found() {
        let chain = Chain::new();
        let older = SolanaDeploymentRefV1 {
            route: [9; 32],
            ..DEPLOYMENT
        };
        let deployments = [older, DEPLOYMENT];
        let view = SolanaMemberViewV1 {
            deployments: &deployments,
            ..view(&[])
        };
        assert!(
            member(&chain)
                .statement(&view, &RECORD, PUBLIC, Instant::now())
                .is_ok()
        );
    }

    #[test]
    fn a_record_is_read_once_and_a_failure_again_after_a_pause() {
        let chain = Chain::new();
        *chain.account.borrow_mut() = Err("not there".to_owned());
        let member = member(&chain);
        let start = Instant::now();
        let ask = |after: Duration| member.statement(&view(&[]), &RECORD, PUBLIC, start + after);
        let unread = Err(SolanaMemberError::Unread("not there".to_owned()));
        assert_eq!(ask(Duration::ZERO), unread);
        *chain.account.borrow_mut() = Ok(record(DEPLOYMENT.program, DEPLOYMENT.route));
        assert_eq!(ask(Duration::from_secs(4)), unread);
        assert_eq!(chain.reads.get(), 1);
        assert!(ask(RETRY_AFTER).is_ok());
        assert_eq!(chain.reads.get(), 2);
        *chain.account.borrow_mut() = Err("gone".to_owned());
        assert!(ask(Duration::from_secs(600)).is_ok());
        assert_eq!(chain.reads.get(), 2);
    }

    #[test]
    fn the_clock_is_never_signed_ahead() {
        let chain = Chain::new();
        let member = member(&chain);
        let start = Instant::now();
        let ask = |seconds, after: Duration| {
            let request = SolanaAttestationRequestV1::Clock { seconds };
            member
                .statement(&view(&[]), &request, PUBLIC, start + after)
                .map(|statement| statement.as_bytes().to_vec())
        };
        let now = Duration::ZERO;
        assert_eq!(ask(601, now), Err(SolanaMemberError::BadClock));
        assert_eq!(chain.reads.get(), 0);
        let not_yet = Err(SolanaMemberError::NotYet { finalized: 1_200 });
        assert_eq!(ask(1_800, now), not_yet);
        assert_eq!(ask(1_200, now).ok(), CONTEXT.clock(1_200));
        assert_eq!(ask(600, now).ok(), CONTEXT.clock(600));
        assert_eq!(ask(2_400, now), not_yet);
        assert_eq!(chain.reads.get(), 1, "one read answers all of them");
        // An endpoint that falls behind does not take back what was finalized.
        chain.clock.set(Some(1_000));
        assert_eq!(ask(1_800, RETRY_AFTER), not_yet);
        assert_eq!(chain.reads.get(), 2);
        chain.clock.set(Some(1_800));
        assert_eq!(ask(1_800, 2 * RETRY_AFTER).ok(), CONTEXT.clock(1_800));
    }

    #[test]
    fn a_failed_clock_read_waits_too_and_an_old_clock_is_read_again() {
        let chain = Chain::new();
        chain.clock.set(None);
        let member = member(&chain);
        let start = Instant::now();
        let ask = |seconds, after: Duration| {
            let request = SolanaAttestationRequestV1::Clock { seconds };
            member
                .statement(&view(&[]), &request, PUBLIC, start + after)
                .map(drop)
        };
        let unread = Err(SolanaMemberError::Unread("no clock".to_owned()));
        assert_eq!(ask(600, Duration::ZERO), unread);
        chain.clock.set(Some(1_200));
        assert_eq!(ask(600, RETRY_AFTER / 2), unread);
        assert_eq!(chain.reads.get(), 1);
        assert_eq!(ask(600, RETRY_AFTER), Ok(()));
        // Within a minute the known clock answers. Later the window counts from the present one.
        let finalized = 1_800 + CLOCK_WINDOW_SECONDS;
        chain.clock.set(Some(finalized));
        assert_eq!(ask(600, CLOCK_FRESH), Ok(()));
        assert_eq!(chain.reads.get(), 2);
        assert_eq!(
            ask(600, RETRY_AFTER + CLOCK_FRESH),
            Err(SolanaMemberError::TooOld { finalized })
        );
        assert_eq!(chain.reads.get(), 3);
    }

    #[test]
    fn old_clocks_are_not_signed() {
        let chain = Chain::new();
        chain.clock.set(Some(60_000 + CLOCK_WINDOW_SECONDS));
        let member = member(&chain);
        let ask = |seconds| {
            let request = SolanaAttestationRequestV1::Clock { seconds };
            member.statement(&view(&[]), &request, PUBLIC, Instant::now())
        };
        assert!(ask(60_000).is_ok());
        assert_eq!(
            ask(59_400),
            Err(SolanaMemberError::TooOld {
                finalized: 60_000 + CLOCK_WINDOW_SECONDS
            })
        );
    }

    #[test]
    fn reads_are_limited_for_each_asker() {
        let chain = Chain::new();
        let member = member(&chain);
        let start = Instant::now();
        let ask = |index: u8, asker, after: Duration| {
            let request = SolanaAttestationRequestV1::Record {
                address: [index; 32],
            };
            member.statement(&view(&[]), &request, asker, start + after)
        };
        let now = Duration::ZERO;
        for index in 0..20 {
            assert!(ask(index, PUBLIC, now).is_ok());
        }
        assert_eq!(ask(20, PUBLIC, now), Err(SolanaMemberError::Busy));
        assert!(ask(3, PUBLIC, now).is_ok(), "known records stay free");
        for (index, asker) in [
            (20, SolanaAskerV1::Own),
            (21, SolanaAskerV1::Peer),
            (22, SolanaAskerV1::Member([1; KEY_LEN])),
            (23, SolanaAskerV1::Member([2; KEY_LEN])),
        ] {
            assert!(ask(index, asker, now).is_ok(), "{asker:?} has its own");
        }
        assert_eq!(member.memory().reads.len(), 5);
        assert!(ask(24, PUBLIC, READ_WINDOW).is_ok());
        assert_eq!(member.memory().reads.len(), 1, "the others start anew");
    }

    #[test]
    fn memory_is_bounded() {
        let now = Instant::now();
        let mut memory = Memory::default();
        for index in 0..2 * REMEMBERED {
            let mut address = [0; 32];
            address[..8].copy_from_slice(&index.to_be_bytes());
            memory.keep(address, record([4; 32], [5; 32]));
            address[31] = 1;
            memory.keep_unread(address, now, String::new());
        }
        assert_eq!(memory.found.len(), REMEMBERED);
        assert_eq!(memory.found_order.len(), REMEMBERED);
        assert_eq!(memory.unread.len(), REMEMBERED);
        memory.keep_unread([7; 32], now + RETRY_AFTER, String::new());
        assert_eq!(memory.unread.len(), 1);
    }
}
