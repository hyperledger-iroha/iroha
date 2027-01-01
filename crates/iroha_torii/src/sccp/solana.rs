//! Signatures of the committee over Solana records and clocks (`specs/sccp.md` §4.13.6).
//!
//! A node first reads what is asked for itself. Only when that gives a statement does it ask the
//! other members, so a request for an unregistered account never reaches them.
//!
//! Every asker has a lane of its own ([`SolanaAskerV1`]): the node's light-client duty, the public
//! route, each committee member, and the other nodes together. What fills one lane holds up no
//! other.

use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use futures_util::stream::{FuturesUnordered, StreamExt as _};
use iroha_crypto::KeyPair;
use iroha_sccp::solana::{
    attestation::{SolanaAttestationV1, SolanaCommitteeV1, SolanaSharesV1},
    member::{
        SolanaAskerV1, SolanaMemberError, SolanaMemberV1, SolanaMemberViewV1, SolanaReads,
        SolanaStatementV1,
    },
    proof::{SolanaLcAdvanceV1, SolanaSourceProofV1},
    request::{SolanaAttestationRequestV1, SolanaAttestedV1, SolanaShareV1},
    statement::{SolanaDeploymentRefV1, SolanaStatementContextV1},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast};

mod service;
pub use service::{MAX_REQUEST_BYTES, committee_state, handler_attestations};
#[cfg(feature = "connect")]
pub(crate) use service::{MAX_SHARE_BYTES, admit_peer, answer_peer, connect};

/// Requests that a node handles at the same time for one other node. A node asks every member once
/// for each request that it collects, so [`places`] gives its own two lanes as many together.
const PLACES: usize = 16;
/// Requests of all other nodes that wait or run at the same time: those of 31 members and of the
/// nodes outside the committee.
#[cfg(feature = "connect")]
pub(crate) const PEER_REQUESTS: usize = 32 * PLACES;
/// Reads of Solana that a node does at the same time for one asker.
const READS_AT_ONCE: usize = 4;
/// How long a request waits for one of them.
const READ_QUEUE: Duration = Duration::from_secs(2);
/// How long the whole committee has for one request, below the timeout of an HTTP route.
const COLLECT: Duration = Duration::from_secs(50);
/// Complete answers that a node remembers. They stay valid until the committee changes.
const ANSWERS: usize = 256;

/// What committed State says about the attesting committee and the Solana deployments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaCommitteeStateV1 {
    /// The networks that a statement binds.
    pub context: SolanaStatementContextV1,
    /// The current generation.
    pub generation: u64,
    /// Its keys in canonical order.
    pub keys: Vec<[u8; 48]>,
    /// The registered deployments.
    pub deployments: Vec<SolanaDeploymentRefV1>,
}

impl SolanaCommitteeStateV1 {
    fn view(&self) -> SolanaMemberViewV1<'_> {
        SolanaMemberViewV1 {
            context: self.context,
            committee: SolanaCommitteeV1 {
                generation: self.generation,
                keys: &self.keys,
            },
            deployments: &self.deployments,
        }
    }
}

/// Why there is no attestation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SolanaCollectError {
    /// This node has no usable Solana endpoints.
    NoEndpoint,
    /// Solana has no active profile and no route.
    Inactive,
    /// This node could not make the statement.
    Own(SolanaMemberError),
    /// Too few members signed before the deadline.
    TooFew {
        /// Good signatures.
        signed: usize,
        /// Signatures that are needed.
        needed: usize,
    },
    /// The committee in State is malformed, or a worker failed.
    Internal,
}

impl fmt::Display for SolanaCollectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEndpoint => {
                formatter.write_str("this node reads no Solana endpoints; ask another one")
            }
            Self::Inactive => formatter.write_str("Solana is not active on this network"),
            Self::Own(error) => error.fmt(formatter),
            Self::TooFew { signed, needed } => write!(
                formatter,
                "{signed} of the {needed} needed validators signed; ask again in a moment"
            ),
            Self::Internal => formatter.write_str("the attestation could not be made"),
        }
    }
}

impl std::error::Error for SolanaCollectError {}

impl From<SolanaMemberError> for SolanaCollectError {
    fn from(error: SolanaMemberError) -> Self {
        Self::Own(error)
    }
}

type Answer = (u64, SolanaAttestationRequestV1, SolanaAttestedV1);
type Outcome = Result<SolanaAttestedV1, SolanaCollectError>;
/// One request of one asker to the committee of a generation.
type Asking = (SolanaAskerV1, u64, SolanaAttestationRequestV1);

/// The share of one member, or why there is none.
pub type Asked = Pin<Box<dyn Future<Output = Result<SolanaShareV1, String>> + Send>>;
/// Asks the member with a consensus key for its share before a deadline.
pub type Ask = Box<dyn Fn([u8; 48], SolanaAttestationRequestV1, Instant) -> Asked + Send + Sync>;

/// The Solana part of a node: it signs as a member and collects the signatures of the others.
pub struct SolanaAttestor {
    member: Arc<SolanaMemberV1<Box<dyn SolanaReads + Send + Sync>>>,
    /// The lanes in use.
    lanes: Mutex<BTreeMap<SolanaAskerV1, Lane>>,
    /// The requests that are being collected.
    collecting: Mutex<Vec<(Asking, broadcast::Sender<Outcome>)>>,
    answers: Mutex<VecDeque<Answer>>,
    ask: OnceLock<Ask>,
}

/// Requests that one asker may have at the same time.
const fn places(asker: SolanaAskerV1) -> usize {
    match asker {
        SolanaAskerV1::Own => PLACES / 4,
        SolanaAskerV1::Public => PLACES - PLACES / 4,
        SolanaAskerV1::Member(_) | SolanaAskerV1::Peer => PLACES,
    }
}

/// What one asker may use at the same time.
#[derive(Debug, Clone)]
struct Lane {
    places: Arc<Semaphore>,
    reads: Arc<Semaphore>,
}

impl Lane {
    fn new(asker: SolanaAskerV1) -> Self {
        Self {
            places: Arc::new(Semaphore::new(places(asker))),
            reads: Arc::new(Semaphore::new(READS_AT_ONCE)),
        }
    }

    /// A permit holds its semaphore, so nobody else has an idle one.
    fn is_idle(&self) -> bool {
        Arc::strong_count(&self.places) == 1 && Arc::strong_count(&self.reads) == 1
    }
}

/// The one of several equal requests that is collected. The others wait for its outcome, or start
/// again when it was given up.
struct Leading<'a> {
    collecting: &'a Mutex<Vec<(Asking, broadcast::Sender<Outcome>)>>,
    asking: Asking,
    outcome: broadcast::Sender<Outcome>,
}

impl Drop for Leading<'_> {
    fn drop(&mut self) {
        locked(self.collecting).retain(|(asking, _)| *asking != self.asking);
    }
}

fn locked<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl fmt::Debug for SolanaAttestor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SolanaAttestor")
            .finish_non_exhaustive()
    }
}

impl SolanaAttestor {
    /// An attestor with the node's consensus key, or `None` when that is no BLS-normal key.
    #[must_use]
    pub fn new(reads: Box<dyn SolanaReads + Send + Sync>, key_pair: KeyPair) -> Option<Self> {
        Some(Self {
            member: Arc::new(SolanaMemberV1::new(reads, key_pair)?),
            lanes: Mutex::default(),
            collecting: Mutex::default(),
            answers: Mutex::default(),
            ask: OnceLock::new(),
        })
    }

    /// Solana's finalized clock in seconds, as this node reads it. Blocks on the endpoints.
    ///
    /// # Errors
    ///
    /// Why the endpoints gave no agreed answer.
    pub fn clock_seconds(&self) -> Result<u64, String> {
        self.member.reads().clock_seconds()
    }

    /// Give the attestor its way to the other members. Only the first call counts.
    pub fn connect(&self, ask: Ask) {
        if self.ask.set(ask).is_err() {
            iroha_logger::warn!("the Solana attestor already has a peer network");
        }
    }

    /// The committee's attestation for `asker` over the peer network of [`Self::connect`].
    ///
    /// # Errors
    ///
    /// Any [`SolanaCollectError`].
    pub async fn attest(
        &self,
        asker: SolanaAskerV1,
        state: SolanaCommitteeStateV1,
        request: SolanaAttestationRequestV1,
    ) -> Result<SolanaAttestedV1, SolanaCollectError> {
        let deadline = Instant::now() + COLLECT;
        let ask = |key| match self.ask.get() {
            Some(ask) => ask(key, request, deadline),
            None => Box::pin(async { Err("this node has no peer network yet".to_owned()) }),
        };
        self.collect(asker, Arc::new(state), request, deadline, ask)
            .await
    }

    /// Take a place for one request of `asker`, or `None` while it has as many as it may.
    fn place(&self, asker: SolanaAskerV1) -> Option<OwnedSemaphorePermit> {
        self.lane(asker).places.try_acquire_owned().ok()
    }

    fn lane(&self, asker: SolanaAskerV1) -> Lane {
        let mut lanes = locked(&self.lanes);
        lanes.retain(|_, lane| !lane.is_idle());
        lanes
            .entry(asker)
            .or_insert_with(|| Lane::new(asker))
            .clone()
    }

    /// This node's own signature, for `asker`, another node that collects. The caller holds a
    /// [`Self::place`] of that node.
    #[cfg(any(feature = "connect", test))]
    ///
    /// # Errors
    ///
    /// Any [`SolanaCollectError`] except [`SolanaCollectError::TooFew`].
    async fn share(
        &self,
        asker: SolanaAskerV1,
        state: Arc<SolanaCommitteeStateV1>,
        request: SolanaAttestationRequestV1,
    ) -> Result<SolanaShareV1, SolanaCollectError> {
        let (_, share) = self.own(state, request, asker).await?;
        Ok(share?)
    }

    /// Join the equal request of the same asker that is being collected, or lead.
    fn lead_or_join(&self, asking: Asking) -> Result<Leading<'_>, broadcast::Receiver<Outcome>> {
        let mut collecting = locked(&self.collecting);
        if let Some((_, outcome)) = collecting.iter().find(|(known, _)| *known == asking) {
            return Err(outcome.subscribe());
        }
        let (outcome, _) = broadcast::channel(1);
        collecting.push((asking, outcome.clone()));
        Ok(Leading {
            collecting: &self.collecting,
            asking,
            outcome,
        })
    }

    /// The committee's attestation. `ask` requests the share of the member with a key.
    ///
    /// # Errors
    ///
    /// Any [`SolanaCollectError`].
    async fn collect<A, F>(
        &self,
        asker: SolanaAskerV1,
        state: Arc<SolanaCommitteeStateV1>,
        request: SolanaAttestationRequestV1,
        deadline: Instant,
        ask: A,
    ) -> Outcome
    where
        A: Fn([u8; 48]) -> F + Send + Sync,
        F: Future<Output = Result<SolanaShareV1, String>> + Send,
    {
        loop {
            if let Some(answer) = self.known(state.generation, &request) {
                return Ok(answer);
            }
            let mut other = match self.lead_or_join((asker, state.generation, request)) {
                Ok(leading) => {
                    let _place = self.place(asker).ok_or(SolanaMemberError::Busy)?;
                    let outcome = self
                        .collect_now(asker, &state, request, deadline, &ask)
                        .await;
                    // Without others there is no receiver.
                    let _ = leading.outcome.send(outcome.clone());
                    return outcome;
                }
                Err(other) => other,
            };
            match tokio::time::timeout_at(deadline.into(), other.recv()).await {
                Ok(Ok(outcome)) => return outcome,
                Ok(Err(_)) => {}
                Err(_) => return Err(SolanaMemberError::Busy.into()),
            }
        }
    }

    async fn collect_now<A, F>(
        &self,
        asker: SolanaAskerV1,
        state: &Arc<SolanaCommitteeStateV1>,
        request: SolanaAttestationRequestV1,
        deadline: Instant,
        ask: &A,
    ) -> Outcome
    where
        A: Fn([u8; 48]) -> F + Send + Sync,
        F: Future<Output = Result<SolanaShareV1, String>> + Send,
    {
        let (statement, own) = self.own(Arc::clone(state), request, asker).await?;
        let own = own.ok();
        let others = state
            .keys
            .iter()
            .filter(|key| own.as_ref().is_none_or(|own| own.key != **key))
            .map(|key| ask(*key));
        let attestation = gather(
            state.view().committee,
            statement.as_bytes(),
            own.as_ref(),
            others,
            deadline,
        )
        .await?;
        let answer = complete(&request, &statement, attestation);
        self.remember(state.generation, request, answer.clone());
        Ok(answer)
    }

    /// Read and sign on a blocking worker. The share is missing outside the committee.
    async fn own(
        &self,
        state: Arc<SolanaCommitteeStateV1>,
        request: SolanaAttestationRequestV1,
        asker: SolanaAskerV1,
    ) -> Result<(SolanaStatementV1, Result<SolanaShareV1, SolanaMemberError>), SolanaCollectError>
    {
        let permit = tokio::time::timeout(READ_QUEUE, self.lane(asker).reads.acquire_owned())
            .await
            .map_err(|_| SolanaMemberError::Busy)?
            .map_err(|_| SolanaCollectError::Internal)?;
        let member = Arc::clone(&self.member);
        let read = crate::panic_recovery::spawn_blocking_recoverable(move || {
            let _permit = permit;
            let view = state.view();
            let statement = member.statement(&view, &request, asker, Instant::now())?;
            let share = member.sign(&view, &statement);
            Ok::<_, SolanaMemberError>((statement, share))
        });
        match read.await {
            Ok(Ok(result)) => Ok(result?),
            _ => Err(SolanaCollectError::Internal),
        }
    }

    fn known(
        &self,
        generation: u64,
        request: &SolanaAttestationRequestV1,
    ) -> Option<SolanaAttestedV1> {
        locked(&self.answers)
            .iter()
            .find(|(of, asked, _)| *of == generation && asked == request)
            .map(|(_, _, answer)| answer.clone())
    }

    fn remember(
        &self,
        generation: u64,
        request: SolanaAttestationRequestV1,
        answer: SolanaAttestedV1,
    ) {
        let mut answers = locked(&self.answers);
        answers.retain(|(of, asked, _)| *of == generation && *asked != request);
        if answers.len() >= ANSWERS {
            answers.pop_front();
        }
        answers.push_back((generation, request, answer));
    }
}

fn complete(
    request: &SolanaAttestationRequestV1,
    statement: &SolanaStatementV1,
    attestation: SolanaAttestationV1,
) -> SolanaAttestedV1 {
    match (request, statement.account()) {
        (SolanaAttestationRequestV1::Record { .. }, Some(account)) => {
            SolanaAttestedV1::Record(SolanaSourceProofV1 {
                program: account.owner,
                record: account.data.clone(),
                attestation,
            })
        }
        (SolanaAttestationRequestV1::Clock { seconds }, _) => {
            SolanaAttestedV1::Clock(SolanaLcAdvanceV1 {
                seconds: *seconds,
                attestation,
            })
        }
        (SolanaAttestationRequestV1::Record { .. }, None) => {
            unreachable!("a record statement keeps its account")
        }
    }
}

/// Take answers as they arrive and stop at the first quorum. Every share is checked alone, about
/// two milliseconds each, so a member that sends a bad one only leaves itself out.
async fn gather<F>(
    committee: SolanaCommitteeV1<'_>,
    statement: &[u8],
    own: Option<&SolanaShareV1>,
    others: impl IntoIterator<Item = F>,
    deadline: Instant,
) -> Result<SolanaAttestationV1, SolanaCollectError>
where
    F: Future<Output = Result<SolanaShareV1, String>>,
{
    let mut shares =
        SolanaSharesV1::new(committee, statement).map_err(|_| SolanaCollectError::Internal)?;
    if let Some(own) = own {
        shares
            .add(&own.key, &own.signature)
            .map_err(|_| SolanaCollectError::Internal)?;
    }
    let mut others: FuturesUnordered<F> = others.into_iter().collect();
    let deadline = tokio::time::Instant::from_std(deadline);
    while shares.is_open() {
        let Ok(Some(answer)) = tokio::time::timeout_at(deadline, others.next()).await else {
            break;
        };
        let refused = match answer {
            Ok(share) => shares
                .add(&share.key, &share.signature)
                .err()
                .map(|error| error.to_string()),
            Err(reason) => Some(reason),
        };
        if let Some(reason) = refused {
            iroha_logger::debug!(%reason, "a validator did not attest a Solana statement");
        }
    }
    shares.finish().ok_or_else(|| SolanaCollectError::TooFew {
        signed: shares.signed(),
        needed: shares.needed(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use iroha_crypto::Algorithm;
    use iroha_sccp::solana::{
        member::SolanaAccountV1, proof::SolanaVerifierV1, record::MINT_MAGIC,
    };

    use super::*;

    const NOW_SECONDS: u64 = 1_798_700_400;
    const RECORD: SolanaAttestationRequestV1 =
        SolanaAttestationRequestV1::Record { address: [6; 32] };
    const CLOCK: SolanaAttestationRequestV1 = SolanaAttestationRequestV1::Clock {
        seconds: NOW_SECONDS,
    };

    struct Chain;

    impl SolanaReads for Chain {
        fn account(&self, _: &[u8; 32]) -> Result<SolanaAccountV1, String> {
            let fields: [&[u8]; 5] = [
                MINT_MAGIC,
                &[5; 32],
                &(NOW_SECONDS * 1_000).to_be_bytes(),
                &7_u64.to_be_bytes(),
                &[8; 32],
            ];
            Ok(SolanaAccountV1 {
                owner: [4; 32],
                data: fields.concat(),
            })
        }

        fn clock_seconds(&self) -> Result<u64, String> {
            Ok(NOW_SECONDS)
        }
    }

    struct Network {
        state: Arc<SolanaCommitteeStateV1>,
        nodes: Vec<SolanaAttestor>,
        asked: AtomicUsize,
    }

    impl Network {
        fn new() -> Self {
            let mut pairs: Vec<_> = (0_u8..4)
                .map(|index| {
                    let pair = KeyPair::from_seed(vec![b't', index], Algorithm::BlsNormal);
                    let key: [u8; 48] =
                        pair.public_key().to_bytes().1.try_into().expect("48 bytes");
                    (key, pair)
                })
                .collect();
            pairs.sort_by_key(|(key, _)| *key);
            Self {
                state: Arc::new(SolanaCommitteeStateV1 {
                    context: SolanaStatementContextV1 {
                        network_id: [1; 32],
                        instance: [2; 32],
                        genesis_hash: [3; 32],
                    },
                    generation: 9,
                    keys: pairs.iter().map(|(key, _)| *key).collect(),
                    deployments: vec![SolanaDeploymentRefV1 {
                        program: [4; 32],
                        route: [5; 32],
                    }],
                }),
                nodes: pairs
                    .into_iter()
                    .map(|(_, pair)| SolanaAttestor::new(Box::new(Chain), pair).expect("a BLS key"))
                    .collect(),
                asked: AtomicUsize::new(0),
            }
        }

        /// Node 0 collects for the public, while the members at `down` do not answer.
        async fn collect(&self, request: SolanaAttestationRequestV1, down: &[usize]) -> Outcome {
            let ask = |key: [u8; 48]| async move {
                self.asked.fetch_add(1, Ordering::SeqCst);
                let index = self.state.keys.binary_search(&key).expect("a member");
                if down.contains(&index) {
                    return Err("down".to_owned());
                }
                self.nodes[index]
                    .share(self.member(0), Arc::clone(&self.state), request)
                    .await
                    .map_err(|error| error.to_string())
            };
            let deadline = Instant::now() + Duration::from_secs(20);
            let state = Arc::clone(&self.state);
            self.nodes[0]
                .collect(SolanaAskerV1::Public, state, request, deadline, ask)
                .await
        }

        fn member(&self, index: usize) -> SolanaAskerV1 {
            SolanaAskerV1::Member(self.state.keys[index])
        }

        fn verifier(&self) -> SolanaVerifierV1<'_> {
            SolanaVerifierV1 {
                context: self.state.context,
                committee: self.state.view().committee,
                taira_now_ms: NOW_SECONDS * 1_000,
            }
        }
    }

    #[tokio::test]
    async fn answers_pass_the_check_that_core_does() {
        let network = Network::new();
        let Ok(SolanaAttestedV1::Record(proof)) = network.collect(RECORD, &[]).await else {
            panic!("expected a proof");
        };
        assert!(network.verifier().open(&proof).is_ok());
        let Ok(SolanaAttestedV1::Clock(advance)) = network.collect(CLOCK, &[2]).await else {
            panic!("expected an advance");
        };
        assert!(matches!(
            network.verifier().advance(0, &advance),
            Ok(Some(_))
        ));
    }

    #[tokio::test]
    async fn one_member_may_be_down_but_not_two() {
        let network = Network::new();
        assert_eq!(
            network.collect(RECORD, &[1, 3]).await,
            Err(SolanaCollectError::TooFew {
                signed: 2,
                needed: 3
            })
        );
        assert!(network.collect(RECORD, &[1]).await.is_ok());
    }

    #[tokio::test]
    async fn the_connected_network_is_asked() {
        let network = Arc::new(Network::new());
        let state = (*network.state).clone();
        let node = &network.nodes[0];
        assert_eq!(
            node.attest(SolanaAskerV1::Own, state.clone(), RECORD).await,
            Err(SolanaCollectError::TooFew {
                signed: 1,
                needed: 3
            })
        );
        let others = Arc::downgrade(&network);
        node.connect(Box::new(move |key, request, _| {
            let network = others.upgrade().expect("the network");
            Box::pin(async move {
                let index = network.state.keys.binary_search(&key).expect("a member");
                network.nodes[index]
                    .share(network.member(0), Arc::clone(&network.state), request)
                    .await
                    .map_err(|error| error.to_string())
            })
        }));
        assert!(node.attest(SolanaAskerV1::Own, state, RECORD).await.is_ok());
    }

    #[tokio::test]
    async fn a_known_answer_asks_nobody() {
        let network = Network::new();
        let first = network.collect(RECORD, &[]).await.expect("an answer");
        let asked = network.asked.load(Ordering::SeqCst);
        assert_eq!(network.collect(RECORD, &[1, 2, 3]).await, Ok(first));
        assert_eq!(network.asked.load(Ordering::SeqCst), asked);
    }

    #[tokio::test]
    async fn an_unregistered_account_asks_nobody() {
        let mut network = Network::new();
        let mut state = (*network.state).clone();
        state.deployments[0].program = [9; 32];
        network.state = Arc::new(state);
        assert!(matches!(
            network.collect(RECORD, &[]).await,
            Err(SolanaCollectError::Own(SolanaMemberError::Refused(_)))
        ));
        assert_eq!(network.asked.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_lane_stops_nobody_else() {
        let network = Network::new();
        let node = &network.nodes[0];
        let slots = u32::try_from(READS_AT_ONCE).expect("a small number");
        let busy = Err(SolanaCollectError::Own(SolanaMemberError::Busy));
        for asker in [SolanaAskerV1::Public, network.member(1)] {
            let reads = node.lane(asker).reads;
            let _all = reads.acquire_many_owned(slots).await.expect("open");
            let state = Arc::clone(&network.state);
            assert_eq!(node.share(asker, state, RECORD).await.map(drop), busy);
            for other in [SolanaAskerV1::Own, network.member(2), SolanaAskerV1::Peer] {
                let state = Arc::clone(&network.state);
                assert!(node.share(other, state, RECORD).await.is_ok(), "{other:?}");
            }
        }
        // The same for the places.
        let _all: Vec<_> = (0..places(SolanaAskerV1::Public))
            .map(|_| node.place(SolanaAskerV1::Public).expect("a place"))
            .collect();
        assert_eq!(network.collect(RECORD, &[]).await.map(drop), busy);
        assert_eq!(network.asked.load(Ordering::SeqCst), 0);
        for other in [SolanaAskerV1::Own, network.member(2), SolanaAskerV1::Peer] {
            assert!(node.place(other).is_some());
        }
    }

    #[test]
    fn idle_lanes_are_forgotten_and_two_lanes_fill_one() {
        let network = Network::new();
        let node = &network.nodes[0];
        let held = node.place(network.member(1)).expect("a place");
        for index in 0..4 {
            drop(node.place(network.member(index)));
        }
        assert!(locked(&node.lanes).len() <= 2, "one in use and the last");
        drop(held);
        drop(node.place(SolanaAskerV1::Peer));
        assert_eq!(locked(&node.lanes).len(), 1);
        assert_eq!(
            places(SolanaAskerV1::Own) + places(SolanaAskerV1::Public),
            places(network.member(0))
        );
    }

    #[tokio::test]
    async fn equal_requests_are_collected_once() {
        let network = Network::new();
        let all = futures_util::future::join_all((0..40).map(|_| network.collect(RECORD, &[])));
        let mut outcomes = all.await;
        assert!(outcomes[0].is_ok());
        outcomes.dedup();
        assert_eq!(outcomes.len(), 1);
        assert_eq!(network.asked.load(Ordering::SeqCst), 3);
        assert!(locked(&network.nodes[0].collecting).is_empty());
    }

    #[tokio::test]
    async fn a_request_goes_on_when_the_first_one_is_given_up() {
        let network = Network::new();
        let node = &network.nodes[0];
        let asking = (SolanaAskerV1::Public, network.state.generation, RECORD);
        let Ok(leading) = node.lead_or_join(asking) else {
            panic!("nobody else asks");
        };
        let give_up = async {
            tokio::task::yield_now().await;
            assert_eq!(leading.outcome.receiver_count(), 1);
            drop(leading);
        };
        let (outcome, ()) = tokio::join!(network.collect(RECORD, &[]), give_up);
        assert!(outcome.is_ok());
    }

    #[tokio::test]
    async fn a_silent_member_does_not_hold_the_answer_past_the_deadline() {
        let network = Network::new();
        let (statement, own) = network.nodes[0]
            .own(Arc::clone(&network.state), RECORD, SolanaAskerV1::Peer)
            .await
            .expect("a statement");
        let silent = (0..3).map(|_| std::future::pending::<Result<SolanaShareV1, String>>());
        let result = gather(
            network.state.view().committee,
            statement.as_bytes(),
            own.ok().as_ref(),
            silent,
            Instant::now() + Duration::from_millis(50),
        )
        .await;
        assert_eq!(
            result,
            Err(SolanaCollectError::TooFew {
                signed: 1,
                needed: 3
            })
        );
    }

    #[test]
    fn answers_are_bounded_and_belong_to_one_generation() {
        let network = Network::new();
        let node = &network.nodes[0];
        let answer = SolanaAttestedV1::Clock(SolanaLcAdvanceV1 {
            seconds: 600,
            attestation: SolanaAttestationV1 {
                generation: 1,
                signers: 7,
                signature: [1; 96],
            },
        });
        for index in 0..2 * ANSWERS as u64 {
            let request = SolanaAttestationRequestV1::Clock { seconds: index };
            node.remember(1, request, answer.clone());
        }
        assert_eq!(locked(&node.answers).len(), ANSWERS);
        node.remember(2, CLOCK, answer.clone());
        assert_eq!(locked(&node.answers).len(), 1);
        assert_eq!(node.known(2, &CLOCK), Some(answer));
        assert_eq!(node.known(1, &CLOCK), None);
    }
}
