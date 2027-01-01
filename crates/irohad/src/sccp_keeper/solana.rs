//! Solana in the light-client duty (`specs/sccp.md` §4.13.6).
//!
//! Solana's light client advances with a clock that the committee attests, so its source is the
//! node's own finalized read and the signatures of the other members, not a chain of proofs.

use std::sync::Arc;

use iroha_config::parameters::actual::SccpLightClientKeeper;
use iroha_core::state::State;
use iroha_crypto::KeyPair;
use iroha_data_model::sccp::light_client::{SccpLcAdvanceBytesV1, SccpLcHeadV1};
use iroha_sccp::{
    light_client::{proof::SccpLcAdvanceV1, solana::SOLANA_MAINNET_GENESIS_HASH},
    solana::{
        member::SolanaAskerV1,
        request::{SolanaAttestationRequestV1, SolanaAttestedV1},
        statement::newest_clock,
    },
};
use iroha_sccp_rpc::solana::SolanaWitness;
use iroha_torii::{SolanaAttestor, solana_committee_state};

use super::{AdvanceBudgetV1, AdvanceSource, BuildError, SccpChainProfilesV1};
use crate::panic_recovery::{join_recoverable, spawn_blocking_recoverable};

/// How long ago the finalized clock must have reached a step before the keeper asks for it. The
/// endpoints of the other members then show it as well.
const SETTLED_SECONDS: u64 = 30;

/// The node's attestor, which signs with its consensus key `key_pair`. Without one the node reads
/// no Solana endpoint and signs nothing about Solana, and the rest of it runs as usual.
pub async fn attestor(
    config: SccpLightClientKeeper,
    key_pair: KeyPair,
) -> Option<Arc<SolanaAttestor>> {
    // The HTTP clients block while they start.
    let built = join_recoverable(spawn_blocking_recoverable(move || {
        let witness = SolanaWitness::from_keeper_config(&config, SOLANA_MAINNET_GENESIS_HASH)
            .map_err(|error| error.to_string())?;
        SolanaAttestor::new(Box::new(witness), key_pair)
            .ok_or_else(|| "the node key is no BLS key".to_owned())
    }))
    .await;
    let error = match built {
        Ok(Ok(attestor)) => return Some(Arc::new(attestor)),
        Ok(Err(error)) => error,
        Err(_panic) => "building the endpoint clients panicked".to_owned(),
    };
    iroha_logger::warn!(%error, "SCCP: this node attests no Solana events");
    None
}

/// Reads the finalized clock in seconds.
type Clock = Box<dyn Fn() -> Result<u64, String> + Send + Sync>;
/// Asks this node for the committee's signatures and waits for them.
type Collect =
    Box<dyn Fn(SolanaAttestationRequestV1) -> Result<SolanaAttestedV1, String> + Send + Sync>;

/// The attested clock as a source of advances.
struct SolanaClock {
    clock: Clock,
    collect: Collect,
}

/// The source of the light-client duty over the node's `attestor`. Call it inside the runtime that
/// runs the node.
pub(super) fn source(attestor: Arc<SolanaAttestor>, state: Arc<State>) -> Arc<dyn AdvanceSource> {
    let runtime = tokio::runtime::Handle::current();
    let reader = Arc::clone(&attestor);
    Arc::new(SolanaClock {
        clock: Box::new(move || reader.clock_seconds()),
        collect: Box::new(move |request| {
            let committee = solana_committee_state(&state)
                .ok_or_else(|| "Solana is not active on this network".to_owned())?;
            // Sources run on blocking workers, so waiting here holds no other task.
            runtime
                .block_on(attestor.attest(SolanaAskerV1::Own, committee, request))
                .map_err(|error| error.to_string())
        }),
    })
}

impl AdvanceSource for SolanaClock {
    fn advance(
        &self,
        _: &SccpChainProfilesV1,
        head: &SccpLcHeadV1,
        _: AdvanceBudgetV1,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
        let finalized = (self.clock)().map_err(BuildError::NotServed)?;
        // A height of Solana's light client is a second of its clock.
        let seconds = newest_clock(finalized.saturating_sub(SETTLED_SECONDS))
            .filter(|seconds| *seconds > head.latest_finalized.source_height)
            .ok_or_else(|| BuildError::UpToDate("no later step of Solana's clock".into()))?;
        match (self.collect)(SolanaAttestationRequestV1::Clock { seconds }) {
            Ok(SolanaAttestedV1::Clock(advance)) if advance.seconds == seconds => {
                SccpLcAdvanceV1::Solana(advance)
                    .to_bytes()
                    .map_err(|error| BuildError::Inconsistent(error.to_string()))
            }
            Ok(_) => Err(BuildError::Inconsistent(
                "the committee attested something else".into(),
            )),
            Err(reason) => Err(BuildError::NotServed(reason)),
        }
    }

    /// The endpoints are asked together, so there is nothing to select.
    fn selection(&self) -> usize {
        0
    }

    fn select(&self, _: usize) {}
}

#[cfg(test)]
mod tests {
    use iroha_data_model::sccp::light_client::SccpLcPointV1;
    use iroha_sccp::solana::{attestation::SolanaAttestationV1, proof::SolanaLcAdvanceV1};

    use super::*;

    const STEP: u64 = 1_798_700_400;

    fn attested(seconds: u64) -> SolanaLcAdvanceV1 {
        SolanaLcAdvanceV1 {
            seconds,
            attestation: SolanaAttestationV1 {
                generation: 3,
                signers: 0b0111,
                signature: [2; 96],
            },
        }
    }

    /// The advance from a head at `head` seconds, with a committee that signs `answer` seconds.
    fn advance(
        clock: Result<u64, &'static str>,
        head: u64,
        answer: Option<u64>,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
        let collect: Collect = Box::new(move |_| {
            answer
                .map(|seconds| SolanaAttestedV1::Clock(attested(seconds)))
                .ok_or_else(|| "two validators are down".to_owned())
        });
        let head = SccpLcHeadV1 {
            latest_set_id: 0,
            latest_finalized: SccpLcPointV1 {
                source_height: head,
                block_hash: [1; 32],
                source_time_ms: head * 1_000,
            },
            last_progress_taira_ms: 0,
        };
        let budget = AdvanceBudgetV1 {
            max_items: 1,
            max_bytes: 1 << 20,
            partial: true,
        };
        SolanaClock {
            clock: Box::new(move || clock.map_err(str::to_owned)),
            collect,
        }
        .advance(SccpChainProfilesV1::genesis(), &head, budget)
    }

    #[test]
    fn the_newest_settled_step_is_attested() {
        for late in [SETTLED_SECONDS, 599 + SETTLED_SECONDS] {
            assert_eq!(
                advance(Ok(STEP + late), STEP - 600, Some(STEP)).expect("an advance"),
                SccpLcAdvanceV1::Solana(attested(STEP))
                    .to_bytes()
                    .expect("a frame")
            );
        }
    }

    #[test]
    fn a_head_at_the_newest_step_asks_nobody() {
        for (clock, head) in [(STEP + 40, STEP), (STEP + 29, STEP - 600), (0, 0)] {
            assert!(matches!(
                advance(Ok(clock), head, None),
                Err(BuildError::UpToDate(_))
            ));
        }
    }

    #[test]
    fn a_missing_or_other_answer_is_no_advance() {
        assert!(matches!(
            advance(Err("no endpoint"), 0, Some(STEP)),
            Err(BuildError::NotServed(_))
        ));
        assert!(matches!(
            advance(Ok(STEP + 40), 0, None),
            Err(BuildError::NotServed(_))
        ));
        assert!(matches!(
            advance(Ok(STEP + 40), 0, Some(STEP - 600)),
            Err(BuildError::Inconsistent(_))
        ));
    }

    #[tokio::test]
    async fn a_node_without_two_endpoints_attests_nothing() {
        let mut config = SccpLightClientKeeper::default();
        config.endpoints.solana.truncate(1);
        assert!(attestor(config, KeyPair::random()).await.is_none());
    }

    #[tokio::test]
    async fn a_node_before_solana_asks_nobody() {
        let key_pair = KeyPair::random_with_algorithm(iroha_crypto::Algorithm::BlsNormal);
        let attestor = attestor(SccpLightClientKeeper::default(), key_pair)
            .await
            .expect("the compiled endpoints are enough");
        let (state, _) = super::super::tests::node();
        assert_eq!(solana_committee_state(&state), None);
        let source = source(attestor, state);
        assert_eq!(source.selection(), 0);
    }
}
