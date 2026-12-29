//! The original Taira network could choose any account with a small stake. Such an account has no
//! registration after the cut. Its open committee still opens, and no other committee does.

use super::*;
use crate::{
    execution_attempt::expect_completed_rejection,
    smartcontracts::{
        Execute as _,
        isi::staking::{prepare_stake_custody_credit, prepare_stake_custody_debit},
    },
    sumeragi::{
        certified_chain::CertifiedChain,
        test_chain::{CertifiedTestChain, fixture_keys},
    },
};
use iroha_data_model::{
    account::Account,
    asset::AssetId,
    consensus::{ConsensusKeyRecord, ConsensusKeyStatus},
    isi::{Mint, Register},
};

/// The last block of epoch 0. It chooses the committee of epoch 2, which is blocks 21 to 30.
const SELECTED: u64 = 10;
const OMITTED: &str = "snapshot omits the owner of a current or frozen committee seat";
const REVOKED: &str = "snapshot revokes or duplicates a retained committee obligation";

struct Seat {
    owner: AccountId,
    key: KeyPair,
}

impl Seat {
    fn new(index: u8, key: KeyPair) -> Self {
        let owner = KeyPair::from_seed(vec![0xA0 + index; 32], Algorithm::Ed25519);
        Self {
            owner: AccountId::new(owner.public_key().clone()),
            key,
        }
    }

    fn peer(&self) -> PeerId {
        PeerId::new(self.key.public_key().clone())
    }

    fn row(&self) -> (LaneId, AccountId) {
        (LaneId::SINGLE, self.owner.clone())
    }

    fn share(&self) -> (LaneId, AccountId, AccountId) {
        (LaneId::SINGLE, self.owner.clone(), self.owner.clone())
    }

    fn custody(&self) -> AssetId {
        let policy = SumeragiNposParameters::default();
        AssetId::new(policy.xor_asset_definition_id, self.owner.clone())
    }

    /// Register this seat as a candidate with the smallest stake.
    fn register(&self, authority: &AccountId, tx: &mut StateTransaction<'_, '_>) {
        let bond = SumeragiNposParameters::default().min_self_bond;
        Register::account(Account::new(self.owner.clone()))
            .execute(authority, tx)
            .unwrap();
        Mint::asset_quantity(bond.clone(), self.custody())
            .execute(authority, tx)
            .unwrap();
        prepare_stake_custody_credit(
            &tx.world,
            LaneId::SINGLE,
            &self.owner,
            &self.custody(),
            &bond,
            &bond,
        )
        .unwrap()
        .apply(&mut tx.world);
        tx.world.public_lane_validators.insert(
            self.row(),
            PublicLaneValidatorRecord {
                lane_id: LaneId::SINGLE,
                validator: self.owner.clone(),
                peer_id: self.peer(),
                stake_account: self.owner.clone(),
                total_stake: bond.clone(),
                self_stake: bond.clone(),
                metadata: Metadata::default(),
                status: PublicLaneValidatorStatus::Active,
                activation_height: 1,
                election_exit_height: None,
                deactivation_height: None,
            },
        );
        tx.world.public_lane_stake_shares.insert(
            self.share(),
            PublicLaneStakeShare {
                lane_id: LaneId::SINGLE,
                validator: self.owner.clone(),
                staker: self.owner.clone(),
                lots: [(1, bond.clone())].into(),
                bonded: bond,
                pending_unbonds: std::collections::BTreeMap::new(),
                metadata: Metadata::default(),
            },
        );
    }

    /// Publish the voting key of a stranger. Genesis holds the keys of the four validators.
    fn publish_key(&self, tx: &mut StateTransaction<'_, '_>) {
        let id = crate::state::derive_validator_key_id(self.key.public_key());
        let record = ConsensusKeyRecord {
            id: id.clone(),
            public_key: self.key.public_key().clone(),
            pop: Some(iroha_crypto::consensus_pop_prove(self.key.private_key()).unwrap()),
            activation_height: 1,
            expiry_height: None,
            replaces: None,
            status: ConsensusKeyStatus::Active,
        };
        tx.world.consensus_keys.insert(id.clone(), record);
        tx.world
            .consensus_keys_by_pk
            .insert(self.key.public_key().to_string(), vec![id]);
    }

    /// Remove the registration and its stake, as the cut does.
    fn end(&self, tx: &mut StateTransaction<'_, '_>) {
        let bond = SumeragiNposParameters::default().min_self_bond;
        prepare_stake_custody_debit(
            &tx.world,
            LaneId::SINGLE,
            &self.owner,
            &self.custody(),
            &bond,
        )
        .unwrap()
        .apply(&mut tx.world);
        tx.world.public_lane_stake_shares.remove(self.share());
        tx.world.public_lane_validators.remove(self.row());
    }
}

/// Edit the World between two blocks.
fn edit(chain: &CertifiedTestChain, edit: impl FnOnce(&mut StateTransaction<'_, '_>)) {
    let time = chain.committed(chain.height()).block_time_ms() + 1;
    chain.setup_world_at(time, edit);
}

/// A certified chain at [`SELECTED`] whose open committee is the four validators and three
/// strangers, in this order.
fn chosen() -> (CertifiedTestChain, Vec<Seat>) {
    let mut chain = CertifiedTestChain::npos_boundary_fixture();
    assert_eq!(chain.height(), SELECTED - 1);
    let strangers =
        [0xD1, 0xD2, 0xD3].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal));
    let seats = (0..)
        .zip(fixture_keys().into_iter().chain(strangers))
        .map(|(index, key)| Seat::new(index, key))
        .collect::<Vec<_>>();
    let authority = chain.genesis_account().clone();
    edit(&chain, |tx| {
        for seat in &seats {
            seat.register(&authority, tx);
        }
        for stranger in &seats[4..] {
            stranger.publish_key(tx);
        }
    });
    chain.commit(Vec::new());
    let boundary = boundary(&chain, SELECTED);
    let frozen = boundary.preparation.unwrap();
    assert_eq!(
        (frozen.selection_height, frozen.target_epoch),
        (SELECTED, 2)
    );
    assert_eq!(peers(&frozen.committee), sorted(&seats));
    assert_eq!(peers(&boundary.next.committee), sorted(&seats[..4]));
    (chain, seats)
}

/// The same chain two blocks later. The registrations of `ended` are in neither image.
fn without(ended: impl Fn(&[Seat]) -> Vec<&Seat>) -> CertifiedTestChain {
    let (mut chain, seats) = chosen();
    edit(&chain, |tx| {
        for seat in ended(&seats) {
            seat.end(tx);
        }
    });
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    chain
}

fn boundary(chain: &CertifiedTestChain, height: u64) -> ValidatorEpochBoundaryV1 {
    let block = chain.committed(height);
    block.commitment().schedule.boundary.clone().unwrap()
}

fn peers(committee: &[ValidatorCommitteeMemberV1]) -> Vec<PeerId> {
    committee
        .iter()
        .map(|seat| seat.validator.clone())
        .collect()
}

fn sorted(seats: &[Seat]) -> Vec<PeerId> {
    let mut peers = seats.iter().map(Seat::peer).collect::<Vec<_>>();
    peers.sort();
    peers
}

/// Check the newest World and the one before it against the certified chain, as a restore does.
fn opens(chain: &CertifiedTestChain, archived: Option<u64>) -> [Result<(), String>; 2] {
    let state = chain.state();
    let budget = state.ivm_execution_budget();
    let network = chain.network_id();
    let height = chain.height();
    let hashes = (1..=height)
        .map(|height| chain.committed(height).block_hash())
        .collect::<Vec<_>>();
    let current_world = state.world.view();
    let previous_world = state.world.try_block_and_revert(&budget).unwrap();
    let mut current = CommittedProgress::start(&current_world, network, height)
        .unwrap()
        .after_taira(archived);
    let mut previous = CommittedProgress::start(&previous_world, network, height - 1)
        .unwrap()
        .after_taira(archived);
    let reader = CertifiedChain::from_pinned(
        state.chain_id_ref(),
        &network,
        &hashes,
        chain.kura(),
        &budget,
    )
    .unwrap();
    for (at, block) in (1..=height).zip(reader.walk(1, height)) {
        let block = block.unwrap();
        current.observe(&block).unwrap();
        if at < height {
            previous.observe(&block).unwrap();
        }
    }
    [current.finish(), previous.finish()].map(|cut| cut.map_err(expect_completed_rejection))
}

fn refused(reason: &str) -> [Result<(), String>; 2] {
    [Err(reason.to_owned()), Err(reason.to_owned())]
}

#[test]
fn a_chosen_account_without_a_registration_opens_in_both_images() {
    let chain = without(|seats| seats[4..].iter().collect());
    for archived in [SELECTED, SELECTED + 1] {
        assert_eq!(opens(&chain, Some(archived)), [Ok(()), Ok(())]);
    }
}

#[test]
fn another_network_keeps_the_complete_check() {
    let chain = without(|seats| seats[4..].iter().collect());
    assert_eq!(opens(&chain, None), refused(OMITTED));
}

/// The network goes on after the last archived block. A committee that this release has chosen
/// needs all its registrations, although an archive is installed.
#[test]
fn a_committee_chosen_after_the_cut_keeps_the_complete_check() {
    let chain = without(|seats| seats[4..].iter().collect());
    assert_eq!(
        opens(&chain, Some(SELECTED - 1)),
        refused(OMITTED),
        "a committee chosen after the archive needs every registration"
    );
}

#[test]
fn a_validator_in_office_needs_its_registration() {
    let chain = without(|seats| seats[..1].iter().chain(&seats[4..]).collect());
    assert_eq!(opens(&chain, Some(SELECTED)), refused(OMITTED));
}

/// Only an absent registration is excused. One that ends inside epoch 2 is still refused.
#[test]
fn a_chosen_account_with_a_registration_keeps_the_complete_check() {
    let (mut chain, seats) = chosen();
    edit(&chain, |tx| {
        seats[4].end(tx);
        seats[5].end(tx);
        let mut record = tx
            .world
            .public_lane_validators
            .get(&seats[6].row())
            .unwrap()
            .clone();
        record.status = PublicLaneValidatorStatus::Exiting(u64::MAX);
        record.election_exit_height = Some(SELECTED + 1);
        record.deactivation_height = Some(25);
        tx.world
            .public_lane_validators
            .insert(seats[6].row(), record);
    });
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    assert_eq!(opens(&chain, Some(SELECTED)), refused(REVOKED));
}

/// Nobody completes the open committee. Its last chance is the end of epoch 1, block 20 here
/// and block 28,800 on Taira. That block cancels it and chooses the next one from the four.
#[test]
fn the_next_boundary_cancels_the_committee_and_chooses_from_the_four() {
    let mut chain = without(|seats| seats[4..].iter().collect());
    let four = peers(&boundary(&chain, SELECTED).next.committee);
    chain.advance_to_npos_pre_boundary_fixture();
    chain.commit(Vec::new());
    let boundary = boundary(&chain, 2 * SELECTED);
    let decided = boundary.next.authorization;
    assert_eq!(
        (decided.epoch, decided.decision),
        (2, ValidatorEpochDecisionV1::RetainAndCancel)
    );
    assert_eq!(peers(&boundary.next.committee), four);
    let frozen = boundary.preparation.unwrap();
    assert_eq!(
        (frozen.selection_height, frozen.target_epoch),
        (2 * SELECTED, 3)
    );
    assert_eq!(peers(&frozen.committee), four);
    // Both images are now after the decision, so the exception is not needed any more.
    chain.commit(Vec::new());
    assert_eq!(opens(&chain, None), [Ok(()), Ok(())]);
}

/// The complete restore of a snapshot gives the end of the archive to both images.
#[cfg(feature = "taira-cut")]
mod restored {
    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        snapshot::CapturedStateSnapshot,
        state::{
            deserialize::{KuraSeed, SnapshotHistory, StateRestoreError},
            native_execution_tip::{
                NativeExecutionTipSnapshot, RestoredCertifiedBlock, RestoredNativeTip,
                TipRestoreError,
            },
        },
    };
    use iroha_allocation::AllocationBudget;
    use iroha_data_model::{NetworkId, block::BlockHeader, sumeragi_finality::KeyedStateRoot};
    use iroha_model_base::chain::ChainId;

    /// The certified history of a fixture chain. It names one of its blocks as the end of an
    /// archive, which no fixture store can hold for a chain with elections.
    struct EndsAt<'c>(&'c CertifiedTestChain, u64);

    impl SnapshotHistory for EndsAt<'_> {
        fn last_archived(&self, _: &Kura) -> Option<u64> {
            Some(self.1)
        }

        fn observes(&self, _: u64) -> bool {
            true
        }

        fn restore_tip(
            &self,
            claim: NativeExecutionTipSnapshot,
            budget: &AllocationBudget,
            chain_id: &ChainId,
            network: &NetworkId,
            hashes: &[HashOf<BlockHeader>],
            _: &Kura,
            observe: &mut dyn FnMut(RestoredCertifiedBlock<'_>) -> Result<(), TipRestoreError>,
        ) -> Result<RestoredNativeTip, TipRestoreError> {
            claim.restore(budget, chain_id, network, hashes, self.0.kura(), observe)
        }

        fn verify_world(
            &self,
            _: &Kura,
            _: &impl WorldReadOnly,
            _: bool,
            _: Option<KeyedStateRoot>,
        ) -> Result<(), StateRestoreError> {
            Ok(())
        }

        fn keyed_claim(
            &self,
            _: bool,
            _: Option<KeyedStateRoot>,
        ) -> Result<Option<KeyedStateRoot>, StateRestoreError> {
            Ok(None)
        }
    }

    #[test]
    fn a_snapshot_opens_only_with_the_end_of_the_archive() {
        let mut chain = without(|seats| seats[4..].iter().collect());
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        // The next block certifies the State of the snapshot.
        chain.commit(Vec::new());
        let open = |last: u64| {
            KuraSeed {
                execution_budget: AllocationBudget::new(
                    iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
                ),
                kura: Kura::blank_kura_for_testing(),
                lane_manifests: chain.state().lane_manifests.read().clone(),
                query_handle: LiveQueryStore::start_test(),
                #[cfg(feature = "telemetry")]
                telemetry: crate::telemetry::StateTelemetry::default(),
            }
            .into_state_with_history(
                snapshot.as_json(),
                &chain.state().nexus_snapshot(),
                false,
                &EndsAt(&chain, last),
            )
            .map(drop)
        };
        open(SELECTED).unwrap();
        let text = open(SELECTED - 1).unwrap_err().to_string();
        assert!(text.contains("world.validator_committee"), "{text}");
        assert!(text.contains(OMITTED), "{text}");
    }
}
