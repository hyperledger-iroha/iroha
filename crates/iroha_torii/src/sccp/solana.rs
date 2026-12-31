//! Signatures of the committee over Solana records and clocks (`specs/sccp.md` §4.13.6).
//!
//! A node first reads what is asked for itself. Only when that gives a statement does it ask the
//! other members, so a request for an unregistered account never reaches them.

use std::{
    collections::VecDeque,
    fmt,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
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
use tokio::sync::Semaphore;

/// Reads of Solana that a node does at the same time for the public, and as many for its peers.
const READS_AT_ONCE: usize = 4;
/// How long a request waits for one of them.
const READ_QUEUE: Duration = Duration::from_secs(2);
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

/// The Solana part of a node: it signs as a member and collects the signatures of the others.
pub struct SolanaAttestor {
    member: Arc<SolanaMemberV1<Box<dyn SolanaReads + Send + Sync>>>,
    public_reads: Arc<Semaphore>,
    peer_reads: Arc<Semaphore>,
    answers: Mutex<VecDeque<Answer>>,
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
            public_reads: Arc::new(Semaphore::new(READS_AT_ONCE)),
            peer_reads: Arc::new(Semaphore::new(READS_AT_ONCE)),
            answers: Mutex::default(),
        })
    }

    /// This node's own signature, for another node that collects.
    ///
    /// # Errors
    ///
    /// Any [`SolanaCollectError`] except [`SolanaCollectError::TooFew`].
    pub async fn share(
        &self,
        state: Arc<SolanaCommitteeStateV1>,
        request: SolanaAttestationRequestV1,
    ) -> Result<SolanaShareV1, SolanaCollectError> {
        let (_, share) = self.own(state, request, SolanaAskerV1::Peer).await?;
        Ok(share?)
    }

    /// The committee's attestation. `ask` requests the share of the member with a key.
    ///
    /// # Errors
    ///
    /// Any [`SolanaCollectError`].
    pub async fn collect<A, F>(
        &self,
        state: Arc<SolanaCommitteeStateV1>,
        request: SolanaAttestationRequestV1,
        deadline: Instant,
        ask: A,
    ) -> Result<SolanaAttestedV1, SolanaCollectError>
    where
        A: Fn([u8; 48]) -> F,
        F: Future<Output = Result<SolanaShareV1, String>>,
    {
        if let Some(answer) = self.known(state.generation, &request) {
            return Ok(answer);
        }
        let (statement, own) = self
            .own(Arc::clone(&state), request, SolanaAskerV1::Public)
            .await?;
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
        let slots = match asker {
            SolanaAskerV1::Public => &self.public_reads,
            SolanaAskerV1::Peer => &self.peer_reads,
        };
        let permit = tokio::time::timeout(READ_QUEUE, Arc::clone(slots).acquire_owned())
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

    fn answers(&self) -> MutexGuard<'_, VecDeque<Answer>> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn known(
        &self,
        generation: u64,
        request: &SolanaAttestationRequestV1,
    ) -> Option<SolanaAttestedV1> {
        self.answers()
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
        let mut answers = self.answers();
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
    shares.finish().ok_or(SolanaCollectError::TooFew {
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

        /// Ask node 0, while the members at `down` do not answer.
        async fn collect(
            &self,
            request: SolanaAttestationRequestV1,
            down: &[usize],
        ) -> Result<SolanaAttestedV1, SolanaCollectError> {
            let ask = |key: [u8; 48]| async move {
                self.asked.fetch_add(1, Ordering::SeqCst);
                let index = self.state.keys.binary_search(&key).expect("a member");
                if down.contains(&index) {
                    return Err("down".to_owned());
                }
                self.nodes[index]
                    .share(Arc::clone(&self.state), request)
                    .await
                    .map_err(|error| error.to_string())
            };
            let deadline = Instant::now() + Duration::from_secs(20);
            self.nodes[0]
                .collect(Arc::clone(&self.state), request, deadline, ask)
                .await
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
    async fn busy_public_reads_do_not_stop_a_peer() {
        let network = Network::new();
        let node = &network.nodes[0];
        let slots = u32::try_from(READS_AT_ONCE).expect("a small number");
        let _all = node.public_reads.acquire_many(slots).await.expect("open");
        assert_eq!(
            network.collect(RECORD, &[]).await,
            Err(SolanaCollectError::Own(SolanaMemberError::Busy))
        );
        assert_eq!(network.asked.load(Ordering::SeqCst), 0);
        assert!(node.share(Arc::clone(&network.state), RECORD).await.is_ok());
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
        assert_eq!(node.answers().len(), ANSWERS);
        node.remember(2, CLOCK, answer.clone());
        assert_eq!(node.answers().len(), 1);
        assert_eq!(node.known(2, &CLOCK), Some(answer));
        assert_eq!(node.known(1, &CLOCK), None);
    }
}
