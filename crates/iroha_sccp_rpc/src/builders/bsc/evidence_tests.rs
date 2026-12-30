//! BSC advance and evidence builders over the synthetic Parlia chain (spec §4.13.5, §11).
//!
//! The light client is bootstrapped at the epoch checkpoint 5 000 and advanced through the set
//! transition announced at the epoch checkpoint 7 000, which the advance records. A burn under
//! the superseded set is proven by a vote attestation while that set is still fresh with the
//! builder's margin, and from the recorded epoch checkpoint afterwards: directly 255 blocks
//! below it, with one `Backfill` 256 blocks below it. Every built piece is verified by the
//! production verifier through [`LightClientReplayV1`].

use std::collections::BTreeMap;

use iroha_data_model::sccp::light_client::SccpLightClientParamsV1;
use iroha_sccp::{
    light_client::{
        self as lc, SccpLcStateView as _, profile::BSC_MAINNET, proof::SccpNormalizedEventV1,
    },
    test_support::{
        bsc::SyntheticParliaChainV1,
        ethereum::{receipt_root_and_proof, successful_receipt, transfer_log},
    },
    v1::evm_abi::TransferToTairaLogV1,
};

use super::*;
use crate::builders::{FRESHNESS_MARGIN_MS, LightClientReplayV1};

const BSC: SccpNetworkV1 = SccpNetworkV1::BscMainnet;
const EMITTER: [u8; 20] = [0x42; 20];
/// The epoch checkpoint announcing the second roster.
const TRANSITION: u64 = 7_000;

fn params() -> SccpLightClientParamsV1 {
    SccpLightClientParamsV1::defaults_for(BSC).expect("external network")
}

/// BSC data served from the synthetic chain: every attestation is signed by the full roster
/// covering its target.
struct ParliaSource {
    chain: SyntheticParliaChainV1,
    finalized: u64,
    events: BTreeMap<[u8; 32], EvmEventBlockV1>,
    /// `(first covered height, announcing checkpoint)` of each roster, ascending.
    rosters: Vec<(u64, u64)>,
}

impl BscSource for ParliaSource {
    fn finalized_number(&self) -> Result<u64, BuildError> {
        Ok(self.finalized)
    }

    fn latest_number(&self) -> Result<u64, BuildError> {
        Ok(self.finalized + 2)
    }

    fn headers_at(&self, numbers: &[u64]) -> Result<Vec<Vec<u8>>, BuildError> {
        Ok(numbers
            .iter()
            .map(|number| self.chain.header(*number).rlp)
            .collect())
    }

    fn event_block(
        &self,
        tx_hash: &[u8; 32],
        _max_proof_bytes: usize,
    ) -> Result<EvmEventBlockV1, BuildError> {
        self.events
            .get(tx_hash)
            .cloned()
            .ok_or_else(|| BuildError::NotServed("not mined".into()))
    }

    fn finalizing_vote(
        &self,
        _profile: &BscChainProfileV1,
        from: u64,
        _until: u64,
    ) -> Result<(Vec<u8>, BscVoteV1), BuildError> {
        let set_height = self
            .rosters
            .iter()
            .rev()
            .find(|(covers, _)| *covers <= from + 1)
            .map(|(_, checkpoint)| *checkpoint)
            .ok_or_else(|| BuildError::NotServed("no roster covers the target".into()))?;
        Ok((
            self.chain.attestation(set_height, usize::MAX, from),
            BscVoteV1 {
                source_number: from,
                source_hash: self.chain.header(from).hash,
                target_number: from + 1,
                target_hash: self.chain.header(from + 1).hash,
            },
        ))
    }
}

fn tx(height: u64) -> [u8; 32] {
    let mut hash = [0_u8; 32];
    hash[..8].copy_from_slice(&height.to_be_bytes());
    hash
}

/// The chain with burns at `burns`, a light client bootstrapped at epoch 5 and advanced by the
/// builder through the transition at 7 000.
fn advanced(burns: &[u64]) -> (ParliaSource, LightClientReplayV1) {
    let log = TransferToTairaLogV1 {
        message_id: [9; 32],
        sender: [3; 20],
        nonce: 4,
        payload: vec![1, 2, 3],
    };
    let (root, receipt_proof) =
        receipt_root_and_proof(&[successful_receipt(vec![transfer_log(EMITTER, &log)])], 0);
    let mut chain = SyntheticParliaChainV1::new([9; 32], 21, 16).with_transition(7, 1, 21, 16);
    for burn in burns {
        chain = chain.with_receipts_root(*burn, root);
    }
    let events = burns
        .iter()
        .map(|burn| {
            (
                tx(*burn),
                EvmEventBlockV1 {
                    header: chain.header(*burn).rlp,
                    number: *burn,
                    transaction_index: 0,
                    receipt_proof: receipt_proof.clone(),
                },
            )
        })
        .collect();
    let now = SyntheticParliaChainV1::time_ms(5_000) + 1_000;
    let initial = lc::verify_bootstrap(BSC, &params(), &chain.bootstrap(5), now)
        .expect("the bootstrap verifies");
    let mut replay = LightClientReplayV1::installed(
        iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
        BSC,
        &initial,
    );
    let source = ParliaSource {
        chain,
        finalized: TRANSITION + 10,
        events,
        rosters: vec![(5_176, 5_000), (TRANSITION + 176, TRANSITION)],
    };
    let budget = AdvanceBudgetV1::for_params(&params(), 262_144);
    let installed = replay.light_client().expect("installed").head;
    let advance = build_advance(&source, &BSC_MAINNET, &installed, budget).expect("advance");
    let at = SyntheticParliaChainV1::time_ms(TRANSITION + 11) + 1_000;
    let delta = replay
        .advance(&advance, at)
        .expect("the transition verifies");
    assert_eq!(delta.new_sets.len(), 1);
    let head = replay.light_client().expect("installed").head;
    assert_eq!(head.latest_set_id, TRANSITION);
    assert!(
        replay
            .state()
            .checkpoint(BSC, TRANSITION)
            .is_some_and(
                |checkpoint| checkpoint.data.block_hash == source.chain.header(TRANSITION).hash
            ),
        "the advance records the epoch checkpoint"
    );
    (source, replay)
}

/// The edge from which the superseded set no longer anchors evidence: `ws_bound_ms` after the
/// transition checkpoint's time, less the builder's margin.
fn stale_edge() -> u64 {
    SyntheticParliaChainV1::time_ms(TRANSITION) + params().ws_bound_ms - FRESHNESS_MARGIN_MS
}

fn decoded(evidence: &SourceEvidenceV1) -> BscSourceProofV1 {
    let SccpSourceProofV1::Bsc(proof) =
        SccpSourceProofV1::from_frame(evidence.proof.as_bytes()).expect("proof frame")
    else {
        panic!("a BSC proof");
    };
    proof
}

fn build(
    source: &ParliaSource,
    replay: &LightClientReplayV1,
    burn: u64,
    now: u64,
) -> SourceEvidenceV1 {
    let evidence = build_evidence(
        &iroha_sccp::light_client::profile::SccpChainProfilesV1::latest().bsc,
        source,
        &tx(burn),
        EthereumEventV1::TransferToTaira { log_index: 0 },
        replay,
        now,
    )
    .expect("evidence");
    let verified = replay
        .verify_evidence(&evidence, now)
        .expect("the evidence verifies");
    assert!(matches!(
        verified.event,
        SccpNormalizedEventV1::TransferToTaira { nonce: 4, .. }
    ));
    assert_eq!(verified.event.locator().source_height, burn);
    evidence
}

#[test]
fn fresh_sets_anchor_a_vote_and_stale_ones_the_epoch_checkpoint() {
    let (source, replay) = advanced(&[6_900]);
    let fresh = build(&source, &replay, 6_900, stale_edge() - 1);
    assert!(fresh.backfills.is_empty());
    let proof = decoded(&fresh);
    assert_eq!(
        proof.anchor,
        BscProofAnchorV1::Finality(BscFinalityV1 {
            set_id: 5_000,
            successor_set_id: Some(TRANSITION),
            attestation: source.chain.attestation(5_000, usize::MAX, 6_900),
        })
    );
    assert_eq!(proof.headers.len(), 1);
    let stale = build(&source, &replay, 6_900, stale_edge());
    assert!(stale.backfills.is_empty());
    let proof = decoded(&stale);
    assert_eq!(
        proof.anchor,
        BscProofAnchorV1::StoredCheckpoint(BscStoredCheckpointRefV1 {
            source_height: TRANSITION,
        })
    );
    assert_eq!(proof.headers.len(), 101);
}

#[test]
fn a_claim_record_keeps_only_the_sets_its_replay_reads() {
    let (source, full) = advanced(&[6_900, TRANSITION - 256]);
    let light_client = full.light_client().expect("installed");
    let mut sets = full.sets().expect("sets");
    // As many superseded sets as BSC leaves within its retention.
    let old = sets[0].clone();
    sets.extend((1..=1_920).map(|set_id| SccpLcConsensusSetV1 {
        set_id,
        superseded_at_source_ms: Some(1),
        ..old.clone()
    }));
    let checkpoints: Vec<_> = full.checkpoint_covering(1).unwrap().into_iter().collect();
    let checkpoints = [
        checkpoints,
        full.checkpoint_covering(TRANSITION)
            .unwrap()
            .into_iter()
            .collect(),
    ]
    .concat();
    let replay = |sets| {
        LightClientReplayV1::new(
            iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
            BSC,
            light_client,
            sets,
            checkpoints.clone(),
        )
    };
    let stored = replay(sets);
    let ids = |sets: &[SccpLcConsensusSetV1]| sets.iter().map(|set| set.set_id).collect::<Vec<_>>();
    for (burn, now) in [
        // Anchored by a vote of the superseded set, then by a backfill from a checkpoint.
        (6_900, stale_edge() - 1),
        (TRANSITION - 256, stale_edge()),
    ] {
        let evidence = build(&source, &full, burn, now);
        let read = stored
            .sets_read_by([], &evidence, now)
            .expect("the evidence verifies");
        assert!(
            ids(&read).iter().all(|id| [5_000, TRANSITION].contains(id)),
            "{:?}",
            ids(&read)
        );
        assert_eq!(
            replay(read).verify_evidence(&evidence, now),
            stored.verify_evidence(&evidence, now),
            "the kept sets replay the claim"
        );
    }
    // Evidence that does not verify has nothing to record.
    let evidence = build(&source, &full, 6_900, stale_edge() - 1);
    assert!(
        replay(Vec::new())
            .sets_read_by([], &evidence, stale_edge() - 1)
            .is_err()
    );
}

#[test]
fn sets_learned_by_a_bundled_advance_are_not_recorded_as_trusted() {
    let (source, full) = advanced(&[6_900]);
    let now = SyntheticParliaChainV1::time_ms(5_000) + 1_000;
    let initial = lc::verify_bootstrap(BSC, &params(), &source.chain.bootstrap(5), now)
        .expect("the bootstrap verifies");
    let before = LightClientReplayV1::installed(
        iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
        BSC,
        &initial,
    );
    let head = before.light_client().expect("installed").head;
    let budget = AdvanceBudgetV1::for_params(&params(), 262_144);
    let advance = build_advance(&source, &BSC_MAINNET, &head, budget).expect("advance");
    let now = SyntheticParliaChainV1::time_ms(TRANSITION + 11) + 1_000;
    let evidence = build(&source, &full, 6_900, now);
    let read = before
        .sets_read_by([&advance], &evidence, now)
        .expect("the bundle verifies");
    assert_eq!(
        read.iter().map(|set| set.set_id).collect::<Vec<_>>(),
        [5_000]
    );
}

#[test]
fn the_epoch_checkpoint_reaches_255_blocks_directly_and_256_with_one_backfill() {
    let (source, replay) = advanced(&[TRANSITION - 255, TRANSITION - 256]);
    let direct = build(&source, &replay, TRANSITION - 255, stale_edge());
    assert!(direct.backfills.is_empty());
    assert_eq!(decoded(&direct).headers.len(), 256);
    let backfilled = build(&source, &replay, TRANSITION - 256, stale_edge());
    assert_eq!(backfilled.backfills.len(), 1);
    let proof = decoded(&backfilled);
    assert_eq!(
        proof.anchor,
        BscProofAnchorV1::StoredCheckpoint(BscStoredCheckpointRefV1 {
            source_height: TRANSITION - 255,
        })
    );
    assert_eq!(proof.headers.len(), 2);
}

#[test]
fn burns_without_a_fresh_set_or_checkpoint_may_be_provable_elsewhere() {
    let (source, replay) = advanced(&[6_900]);
    let bare = LightClientReplayV1::new(
        iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
        BSC,
        replay.light_client().expect("installed"),
        replay.sets().expect("sets"),
        Vec::new(),
    );
    assert!(matches!(
        build_evidence(
            &iroha_sccp::light_client::profile::SccpChainProfilesV1::latest().bsc,
            &source,
            &tx(6_900),
            EthereumEventV1::TransferToTaira { log_index: 0 },
            &bare,
            stale_edge(),
        ),
        Err(BuildError::NotServed(_))
    ));
    assert!(matches!(
        build_evidence(
            &iroha_sccp::light_client::profile::SccpChainProfilesV1::latest().bsc,
            &source,
            &tx(1),
            EthereumEventV1::TransferToTaira { log_index: 0 },
            &replay,
            stale_edge(),
        ),
        Err(BuildError::NotServed(_))
    ));
}

/// BSC data served from the headers alone, so that the builder has to find the votes in them.
struct Headers {
    chain: SyntheticParliaChainV1,
    latest: u64,
    /// The largest number of headers one read asked for.
    widest: std::cell::Cell<usize>,
}

impl BscSource for Headers {
    fn finalized_number(&self) -> Result<u64, BuildError> {
        Ok(self.latest - 2)
    }

    fn latest_number(&self) -> Result<u64, BuildError> {
        Ok(self.latest)
    }

    fn headers_at(&self, numbers: &[u64]) -> Result<Vec<Vec<u8>>, BuildError> {
        self.widest.set(self.widest.get().max(numbers.len()));
        numbers
            .iter()
            .map(|number| {
                (*number <= self.latest)
                    .then(|| self.chain.header(*number).rlp)
                    .ok_or_else(|| BuildError::NotServed(format!("block {number}")))
            })
            .collect()
    }

    fn event_block(
        &self,
        _tx_hash: &[u8; 32],
        _max_proof_bytes: usize,
    ) -> Result<EvmEventBlockV1, BuildError> {
        Err(BuildError::NotServed("the transaction".into()))
    }
}

#[test]
fn a_transition_is_learned_across_a_long_pause_of_fast_finality() {
    let chain = SyntheticParliaChainV1::new([9; 32], 21, 16).with_transition(7, 1, 21, 16);
    let now = SyntheticParliaChainV1::time_ms(5_000) + 1_000;
    let initial = lc::verify_bootstrap(BSC, &params(), &chain.bootstrap(5), now)
        .expect("the bootstrap verifies");
    let replay = LightClientReplayV1::installed(
        iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
        BSC,
        &initial,
    );
    let head = replay.light_client().expect("installed").head;
    let budget = AdvanceBudgetV1::for_params(&params(), 262_144);
    // The old set votes on targets up to 7 176, so the last block it can finalize is 7 174.
    for source in [
        TRANSITION,
        TRANSITION + 31,
        TRANSITION + 98,
        TRANSITION + 174,
    ] {
        let served = Headers {
            chain: chain.with_attestation(source + 2, 5_000, source),
            latest: source + 10,
            widest: std::cell::Cell::new(0),
        };
        let advance = build_advance(&served, &BSC_MAINNET, &head, budget).expect("advance");
        let mut replay = replay.clone();
        let at = SyntheticParliaChainV1::time_ms(served.latest) + 1_000;
        let delta = replay.advance(&advance, at).expect("the step verifies");
        assert_eq!(delta.new_sets.len(), 1, "finalized {source}");
        // Until a vote arrives there is nothing to prove, and all of the window was searched.
        let paused = Headers {
            chain: chain.clone(),
            latest: source + 10,
            widest: std::cell::Cell::new(0),
        };
        assert!(matches!(
            paused.finalizing_vote(&BSC_MAINNET, TRANSITION, source),
            Err(BuildError::NotServed(_))
        ));
        assert!(paused.widest.get() <= ATTESTATION_SCAN as usize);
    }
    // A vote for a block outside the wanted range does not count.
    let late = Headers {
        chain: chain.with_attestation(TRANSITION + 42, 5_000, TRANSITION + 40),
        latest: TRANSITION + 100,
        widest: std::cell::Cell::new(0),
    };
    assert!(
        late.finalizing_vote(&BSC_MAINNET, TRANSITION, TRANSITION + 39)
            .is_err()
    );
    let (_, vote) = late
        .finalizing_vote(&BSC_MAINNET, TRANSITION, TRANSITION + 40)
        .expect("the vote");
    assert_eq!(vote.source_number, TRANSITION + 40);
}

#[test]
fn unchanged_sets_advance_from_the_newest_finalized_epoch_checkpoint() {
    let (mut source, mut replay) = advanced(&[]);
    let budget = AdvanceBudgetV1::for_params(&params(), 262_144);
    let head = |replay: &LightClientReplayV1| replay.light_client().expect("installed").head;
    // No epoch checkpoint after the newest set's own is finalized yet: nothing refreshes it.
    assert!(matches!(
        build_advance(&source, &BSC_MAINNET, &head(&replay), budget),
        Err(BuildError::UpToDate(_))
    ));
    // The next finalized epoch checkpoint re-announces the newest set; the advance steps from it
    // to a finalized descendant, so it becomes the head the newest set's freshness counts from.
    let next = TRANSITION + BSC_MAINNET.epoch_length;
    source.finalized = next + 10;
    let advance = build_advance(&source, &BSC_MAINNET, &head(&replay), budget).expect("advance");
    let at = SyntheticParliaChainV1::time_ms(next + 11) + 1_000;
    let delta = replay.advance(&advance, at).expect("the refresh verifies");
    assert!(delta.new_sets.is_empty());
    let head = head(&replay);
    assert_eq!(head.latest_set_id, TRANSITION);
    assert_eq!(head.latest_finalized.source_height, next);
    assert_eq!(
        head.latest_finalized.block_hash,
        source.chain.header(next).hash
    );
    // The same checkpoint once more would verify without moving the head, also when the
    // endpoint stays there or falls behind.
    for finalized in [next + 20, TRANSITION + 10] {
        source.finalized = finalized;
        assert!(matches!(
            build_advance(&source, &BSC_MAINNET, &head, budget),
            Err(BuildError::UpToDate(_))
        ));
    }
}

/// An endpoint that reports finality at the end of the height range and answers every height
/// with one valid header: forever one that changes no set, or nothing after `until`.
struct Endless {
    header: Vec<u8>,
    until: u64,
    read: std::cell::Cell<u64>,
    widest: std::cell::Cell<usize>,
}

impl BscSource for Endless {
    fn finalized_number(&self) -> Result<u64, BuildError> {
        Ok(u64::MAX)
    }

    fn latest_number(&self) -> Result<u64, BuildError> {
        Ok(u64::MAX)
    }

    fn headers_at(&self, numbers: &[u64]) -> Result<Vec<Vec<u8>>, BuildError> {
        self.read.set(self.read.get() + numbers.len() as u64);
        self.widest.set(self.widest.get().max(numbers.len()));
        if numbers.iter().any(|number| *number > self.until) {
            return Err(BuildError::NotServed("the header".into()));
        }
        Ok(vec![self.header.clone(); numbers.len()])
    }

    fn event_block(
        &self,
        _tx_hash: &[u8; 32],
        _max_proof_bytes: usize,
    ) -> Result<EvmEventBlockV1, BuildError> {
        Err(BuildError::NotServed("the transaction".into()))
    }

    fn finalizing_vote(
        &self,
        _profile: &BscChainProfileV1,
        _from: u64,
        _until: u64,
    ) -> Result<(Vec<u8>, BscVoteV1), BuildError> {
        Err(BuildError::NotServed("a vote".into()))
    }
}

#[test]
fn an_invented_finality_costs_a_bounded_walk_in_small_reads() {
    let (source, replay) = advanced(&[]);
    let head = replay.light_client().expect("installed").head;
    let budget = AdvanceBudgetV1::for_params(&params(), 262_144);
    let epoch = BSC_MAINNET.epoch_length;
    for (until, read) in [
        (u64::MAX, MAX_CHECKPOINT_WALK + 2),
        (TRANSITION + 20 * epoch, 34),
    ] {
        let endless = Endless {
            header: source.chain.header(TRANSITION).rlp,
            until,
            read: std::cell::Cell::new(0),
            widest: std::cell::Cell::new(0),
        };
        assert!(matches!(
            build_advance(&endless, &BSC_MAINNET, &head, budget),
            Err(BuildError::NotServed(_))
        ));
        assert_eq!(endless.read.get(), read);
        assert_eq!(endless.widest.get(), budget.max_items);
    }
}

#[test]
fn a_source_that_fails_midway_still_advances_the_light_client() {
    let (mut source, _) = advanced(&[]);
    let now = SyntheticParliaChainV1::time_ms(5_000) + 1_000;
    let initial = lc::verify_bootstrap(BSC, &params(), &source.chain.bootstrap(5), now)
        .expect("the bootstrap verifies");
    let mut replay = LightClientReplayV1::installed(
        iroha_sccp::light_client::profile::SccpChainProfilesV1::latest(),
        BSC,
        &initial,
    );
    let head = replay.light_client().expect("installed").head;
    let budget = AdvanceBudgetV1::for_params(&params(), 262_144);
    // The refresh after the transition needs a vote that this source does not have.
    source.finalized = TRANSITION + BSC_MAINNET.epoch_length + 10;
    let whole = build_advance(&source, &BSC_MAINNET, &head, budget.whole()).expect("both steps");
    let served = Headers {
        chain: source
            .chain
            .with_attestation(TRANSITION + 2, 5_000, TRANSITION),
        latest: source.finalized + 2,
        widest: std::cell::Cell::new(0),
    };
    let part = build_advance(&served, &BSC_MAINNET, &head, budget).expect("the first step");
    // A caller that can ask another source learns that this one stopped short.
    assert!(matches!(
        build_advance(&served, &BSC_MAINNET, &head, budget.whole()),
        Err(BuildError::NotServed(_))
    ));
    let steps = |advance: &SccpLcAdvanceBytesV1| {
        let SccpLcAdvanceV1::Bsc(advance) =
            SccpLcAdvanceV1::from_frame(advance.as_bytes()).expect("frame")
        else {
            panic!("a BSC advance");
        };
        advance.steps.len()
    };
    assert_eq!((steps(&whole), steps(&part)), (2, 1));
    let at = SyntheticParliaChainV1::time_ms(served.latest) + 1_000;
    let delta = replay.advance(&part, at).expect("the step verifies");
    assert_eq!(delta.new_sets.len(), 1);
}
