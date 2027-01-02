//! The node's own walk over the epoch changes after A.
//!
//! Every strict start after the first epoch change of the adopted network takes this walk, and
//! it gives each block to the committee check. The archive is the public originals 1 to 3. Fixture
//! committees signed the blocks from 4 on. No State executed them, and the walk needs none: it
//! reads only the journal.
//!
//! | Block | What it certifies |
//! |---|---|
//! | 4 to 10 | the first epoch after A, four seats; a beacon pulse at 9 |
//! | 10 | the next epoch with the same four seats, and the choice of seven seats for 21 |
//! | 11 to 20 | that epoch; a pulse of its beacon at 19 |
//! | 20 | the seven chosen seats take office, or the choice is cancelled and the four seats stay |
//! | 21 to 23 | signed by five of the seven seats, or by three of the four |

use super::*;
use crate::{
    beacon::{
        InMemoryGlobalThresholdBeaconPartialSignerV1, ValidatedGlobalThresholdBeaconSessionV1,
        global_threshold_beacon_npos_successor_seed_v1,
    },
    kura::taira_fixture::{ArchiveFixture, Startup, configured_kura, store_adopted_journal},
    sumeragi::certified_chain::taira_suffix_fixture::{PARENT_WORLD, SuffixAuthor, SuffixBlock},
    validator_committee_evidence::tests::{beacon_fixture, boundary_fixture, sign_pulse_fixture},
};
use iroha_crypto::{Algorithm, Hash, KeyPair, bls_normal_pop_prove};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    consensus::{FinalizedGlobalThresholdBeaconPulseV1, GlobalThresholdBeaconPulseContextV1},
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorCommitteeMemberV1,
        ValidatorEpochAuthorizationV1, ValidatorEpochBoundaryV1, ValidatorEpochContextV1,
        ValidatorEpochDecisionV1,
    },
    sumeragi_finality::{
        ScheduleOutcome, pq::TAIRA_CHAIN_ID_V1, taira_history::migration::TairaMigrationEvidenceV1,
    },
};
use iroha_model_base::peer::PeerId;

/// Last archived height.
const A: u64 = 3;
/// Last height of the first epoch after A. Its block chooses the committee for 21.
const CHANGE: u64 = 10;
/// Last height of the second epoch. Its block puts the chosen committee in office.
const ROTATION: u64 = 20;

/// Every block that the walk gave to its observer, with the height in its header.
type Observed = Vec<(u64, ScheduleOutcome)>;

/// The keys of the public fixture seeds, in the order of a committee.
fn keys(seeds: impl IntoIterator<Item = u8>) -> Vec<KeyPair> {
    let mut keys = seeds
        .into_iter()
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    keys
}

/// The blocks after A as their committees sign them.
struct Suffix {
    archive: ArchiveFixture,
    author: SuffixAuthor,
    /// The one beacon ceremony of the four seats. Its pulses choose both epoch changes.
    beacon: (
        ValidatedGlobalThresholdBeaconSessionV1,
        Vec<InMemoryGlobalThresholdBeaconPartialSignerV1>,
    ),
    blocks: Vec<SuffixBlock>,
    /// The epochs after A, in order.
    epochs: Vec<ValidatorEpochContextV1>,
    /// The epoch changes as they were signed.
    changes: Vec<ValidatorEpochBoundaryV1>,
}

impl Suffix {
    /// Sign the blocks up to [`CHANGE`]. `alter` can change the epoch change before it is signed.
    fn with_change(alter: impl FnOnce(&mut ValidatorEpochBoundaryV1)) -> Self {
        let archive = ArchiveFixture::new();
        let mut author = SuffixAuthor::after(archive.anchor(), keys(1..=4), CHANGE);
        let epochs = vec![author.epoch().clone()];
        let blocks = author.extend(5);
        let beacon = beacon_fixture(
            author.network(),
            author.keys(),
            author.parent().1,
            &AllocationBudget::new(64 * 1024 * 1024),
        );
        let mut suffix = Self {
            archive,
            author,
            beacon,
            blocks,
            epochs,
            changes: Vec::new(),
        };
        let pulse = suffix.pulse();
        let (height, parent, ..) = suffix.author.parent();
        assert_eq!(height + 1, CHANGE);
        let (_, mut change) = boundary_fixture(suffix.author.epoch(), CHANGE, parent, &pulse);
        // The helper names the beacon of a ceremony of its own. Name the one that signs here, and
        // let the choice of the seven seats build on exactly this epoch.
        let beacon = suffix.beacon.0.record();
        let authorization = &mut change.next.authorization;
        authorization.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
            session_id: beacon.session_id,
            transcript_hash: beacon.transcript_hash,
        });
        change
            .preparation
            .as_mut()
            .unwrap()
            .preparing_authorization_id = authorization.authorization_id().unwrap();
        alter(&mut change);
        suffix.change(change);
        suffix
    }

    /// Go on to [`ROTATION`]. Its block puts the committee with the keys of `seeds` in office.
    fn rotate(&mut self, seeds: impl IntoIterator<Item = u8>) {
        let keys = keys(seeds);
        self.settle(|suffix, pulse| suffix.activated(pulse, &keys));
        self.author.hand_over(keys);
    }

    /// Go on to [`ROTATION`]. Its block begins the epoch that `next` makes from the pulse at 19.
    fn settle(
        &mut self,
        next: impl FnOnce(&Self, &FinalizedGlobalThresholdBeaconPulseV1) -> ValidatorEpochContextV1,
    ) {
        self.ordinary(8);
        let pulse = self.pulse();
        let (height, parent, ..) = self.author.parent();
        assert_eq!(height + 1, ROTATION);
        let change = ValidatorEpochBoundaryV1 {
            version: 1,
            height: ROTATION,
            predecessor_context_id: self.author.epoch().context_id().unwrap(),
            selection_anchor: parent,
            next: next(self, &pulse),
            // Nobody is chosen for 31. An epoch change may say so, and no block here comes there.
            preparation: None,
        };
        self.change(change);
    }

    /// The epoch from 21 on if block [`ROTATION`] cancels the choice of block 10: the four seats
    /// in office, their generation and their beacon stay.
    fn cancelled(&self, pulse: &FinalizedGlobalThresholdBeaconPulseV1) -> ValidatorEpochContextV1 {
        let current = self.author.epoch();
        let chosen = self.changes[0].preparation.as_ref().unwrap();
        ValidatorEpochContextV1 {
            authorization: ValidatorEpochAuthorizationV1 {
                epoch: chosen.target_epoch,
                first_height: chosen.first_height,
                last_height: chosen.last_height,
                previous_authorization_id: current.authorization.authorization_id().unwrap(),
                transition_id: chosen.transition_id().unwrap(),
                decision: ValidatorEpochDecisionV1::RetainAndCancel,
                ..current.authorization
            },
            leader_seed: global_threshold_beacon_npos_successor_seed_v1(
                pulse,
                ROTATION,
                chosen.target_epoch,
            ),
            ..current.clone()
        }
    }

    /// The same epoch if the choice takes effect. `keys` are the seats that take office.
    fn activated(
        &self,
        pulse: &FinalizedGlobalThresholdBeaconPulseV1,
        keys: &[KeyPair],
    ) -> ValidatorEpochContextV1 {
        let chosen = self.changes[0].preparation.as_ref().unwrap();
        let mut next = self.cancelled(pulse);
        next.committee = keys
            .iter()
            .map(|key| ValidatorCommitteeMemberV1 {
                validator: PeerId::new(key.public_key().clone()),
                proof_of_possession: bls_normal_pop_prove(key.private_key()).unwrap(),
            })
            .collect();
        next.authorization = ValidatorEpochAuthorizationV1 {
            decision: ValidatorEpochDecisionV1::Activate,
            authority_generation: chosen.authority_generation,
            // The journal holds no evidence of the ceremony of the seven seats. The walk
            // compares only its session, which the choice names.
            beacon: BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
                session_id: chosen.beacon_session_id().unwrap(),
                transcript_hash: [0x74; 32],
            }),
            ..next.authorization
        };
        next.authorization.authority_id = next.generation().generation_id().unwrap();
        next
    }

    /// Sign `count` blocks that carry neither a pulse nor an epoch change.
    fn ordinary(&mut self, count: usize) {
        self.blocks.extend(self.author.extend_unauthorized(count));
    }

    /// Sign the next block with a pulse from the beacon of the epoch in force.
    fn pulse(&mut self) -> FinalizedGlobalThresholdBeaconPulseV1 {
        let proposal = self.author.propose();
        let (height, parent, core_hash, result) = self.author.parent();
        let epoch = self.author.epoch();
        let pulse = sign_pulse_fixture(
            &self.beacon,
            height + 1,
            parent,
            GlobalThresholdBeaconPulseContextV1 {
                instance: self.author.instance().0,
                epoch: epoch.authorization.epoch,
                epoch_context_id: epoch.context_id().unwrap(),
                parent_consensus_hash: core_hash.0,
                parent_result: result.0,
            },
        );
        let block = self.author.commit(proposal, Some(pulse.clone()), None);
        self.blocks.push(block);
        pulse
    }

    /// Sign the next block with `change`.
    fn change(&mut self, change: ValidatorEpochBoundaryV1) {
        let proposal = self.author.propose();
        let block = self.author.commit(proposal, None, Some(change.clone()));
        self.blocks.push(block);
        self.epochs.push(change.next.clone());
        self.changes.push(change);
    }
}

struct AdoptedJournal {
    archive: ArchiveFixture,
    kura: Arc<Kura>,
    hashes: Vec<HashOf<BlockHeader>>,
    /// The current blocks from A+1 on.
    blocks: Vec<SuffixBlock>,
    epochs: Vec<ValidatorEpochContextV1>,
    changes: Vec<ValidatorEpochBoundaryV1>,
}

/// World root on which every fixture block claims to have executed.
fn world() -> [u8; 32] {
    Hash::new(PARENT_WORLD).into()
}

/// The facts that the four validators sign at the cut. The walk compares the two World roots and
/// the exact A+2. Nothing here reads the other values.
fn facts(second: &SuffixBlock) -> TairaMigrationEvidenceV1 {
    TairaMigrationEvidenceV1 {
        source_snapshot: [1; 32],
        published_source: world(),
        monetary_rows: [2; 32],
        external_index: [3; 32],
        external_receipts: [4; 32],
        all_index: [5; 32],
        all_receipts: [6; 32],
        obligations: [7; 32],
        authorization: [8; 32],
        release: [9; 32],
        target_snapshot: [10; 32],
        published_target: world(),
        target_context: [11; 32],
        successor_block: second.block.hash(),
        successor_result: second.result.0,
        reservations_count: 1,
        reservations_sha256: [12; 32],
    }
}

impl AdoptedJournal {
    /// Store the archive and the blocks as a node holds them.
    fn store(suffix: Suffix) -> Self {
        let Suffix {
            archive,
            blocks,
            epochs,
            changes,
            ..
        } = suffix;
        let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
        let mut opened = archive.open(&pins).unwrap();
        opened.commission_unsigned_for_tests(facts(&blocks[1]));
        let frames = archive.frames();
        let hashes = (1..=A)
            .map(|height| archive.proof(height).block_header.hash())
            .chain(blocks.iter().map(|block| block.block.hash()))
            .collect::<Vec<_>>();
        let kura = configured_kura(opened, &hashes, &frames, Startup::Complete);
        let current = blocks
            .iter()
            .map(|block| block.block.clone())
            .collect::<Vec<_>>();
        store_adopted_journal(&kura, &hashes, &frames, &current);
        Self {
            archive,
            kura,
            hashes,
            blocks,
            epochs,
            changes,
        }
    }

    /// Last height of the journal.
    fn last(&self) -> u64 {
        u64::try_from(self.hashes.len()).unwrap()
    }

    /// The epoch changes before `height`.
    fn changes_before(&self, height: u64) -> usize {
        self.changes
            .iter()
            .filter(|change| change.height < height)
            .count()
    }

    /// The native tip that a snapshot at `height` holds.
    fn decision(&self, height: u64) -> NativeExecutionTip {
        let block = &self.blocks[usize::try_from(height - A - 1).unwrap()];
        let header = block.block.header();
        NativeExecutionTip(NativeExecutionTipRecord {
            root_scope: SumeragiRootScope::Global,
            height,
            creation_time_ms: u64::try_from(header.creation_time().as_millis()).unwrap(),
            iroha_hash: header.hash(),
            core_hash: block.core_hash.0,
            result: block.result.0,
        })
    }

    /// Take the walk of a node that starts from a snapshot at `tip`. The journal holds `tip + 1`.
    fn restart(&self, tip: u64) -> (Observed, Result<Option<KeyedStateRoot>, TipRestoreError>) {
        let mut observed = Observed::new();
        let claim = NativeExecutionTipSnapshot::from_original(
            Some(self.decision(tip)),
            Some(Some(self.decision(tip - 1))),
        );
        let restored = claim
            .restore(
                &AllocationBudget::new(512 * 1024 * 1024),
                &TAIRA_CHAIN_ID_V1.into(),
                &self.archive.anchor().network_id(),
                &self.hashes[..usize::try_from(tip).unwrap()],
                &self.kura,
                &mut |block| {
                    let RestoredCertifiedBlock::Taira(block) = block else {
                        panic!("the walk of an adopted store has one source");
                    };
                    observed.push((
                        block.header().height().get(),
                        block.commitment().schedule.clone(),
                    ));
                    Ok(())
                },
            )
            .map(|restored| restored.state_root);
        (observed, restored)
    }
}

/// Start from snapshots at `tips`. Each walk must accept the journal and give the committee check
/// every block once and in order, with the epoch and the epoch change that were signed.
fn assert_walks(journal: &AdoptedJournal, tips: [u64; 4]) {
    for tip in tips {
        let (observed, restored) = journal.restart(tip);
        let root = restored.unwrap_or_else(|error| panic!("restart at {tip}: {error:?}"));
        assert_eq!(root, Some(KeyedStateRoot(world())), "restart at {tip}");
        assert!(
            observed.iter().map(|(height, _)| *height).eq(1..=tip),
            "restart at {tip}"
        );
        let changes = observed
            .iter()
            .filter_map(|(_, schedule)| schedule.boundary.as_ref());
        assert!(
            changes.eq(&journal.changes[..journal.changes_before(tip + 1)]),
            "restart at {tip}"
        );
        for (height, schedule) in observed.iter().filter(|(height, _)| *height > A) {
            assert_eq!(
                schedule.current,
                journal.epochs[journal.changes_before(*height)],
                "restart at {tip}, block {height}"
            );
        }
    }
}

/// Each walk that meets the block at `refused` must refuse it with `expected`. This block and the
/// blocks after it never reach the committee check.
fn assert_refused(journal: &AdoptedJournal, refused: u64, expected: &str) {
    let (_, before) = journal.restart(refused - 2);
    assert_eq!(before.unwrap(), Some(KeyedStateRoot(world())));
    for tip in [refused - 1, refused, journal.last() - 1] {
        let (observed, restored) = journal.restart(tip);
        let reason = match restored {
            Err(TipRestoreError::History(reason)) => reason,
            other => panic!("restart at {tip} must refuse block {refused}: {other:?}"),
        };
        assert!(reason.contains(expected), "restart at {tip}: {reason}");
        assert!(
            observed.iter().map(|(height, _)| *height).eq(1..refused),
            "restart at {tip}"
        );
    }
}

/// Building the signed journal and walking it together exceeds libtest's stack in debug builds.
/// Keep the whole fixture on a Sumeragi worker, including construction of the original archive.
fn run_epoch_case(test: fn()) {
    crate::sumeragi::threads::sumeragi_thread_builder("taira-epoch-change")
        .spawn(test)
        .expect("spawn Taira epoch change fixture")
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

#[test]
fn a_restart_walks_over_the_first_epoch_change_after_a() {
    run_epoch_case(|| {
        let mut suffix = Suffix::with_change(|_| {});
        suffix.ordinary(6);
        let journal = AdoptedJournal::store(suffix);
        let [first, next] = &journal.epochs[..] else {
            panic!("one epoch change");
        };
        assert_ne!(next, first);
        assert_eq!(next.committee, first.committee);
        assert_eq!(next.authorization.first_height, CHANGE + 1);
        // The last start before the change, the one at it, the first after it, and a later one.
        assert_walks(
            &journal,
            [CHANGE - 1, CHANGE, CHANGE + 1, journal.last() - 1],
        );
    });
}

#[test]
fn a_restart_refuses_an_epoch_change_that_its_pulse_did_not_select() {
    run_epoch_case(|| {
        // The committee signed this change with a full quorum. Only its leader seed is not the one
        // that the certified pulse at 9 gives.
        let mut suffix = Suffix::with_change(|change| change.next.leader_seed[0] ^= 1);
        suffix.ordinary(6);
        let journal = AdoptedJournal::store(suffix);
        assert_refused(
            &journal,
            CHANGE,
            "boundary leader seed differs from certified fresh pulse",
        );
    });
}

/// The walk keeps only the last decisions, but block 20 must settle the choice of block 10. So a
/// walk needs that block ten heights later. The network that goes on after A is in this case at
/// each of its epoch changes.
#[test]
fn a_restart_walks_over_the_first_block_of_new_members() {
    run_epoch_case(|| {
        let mut suffix = Suffix::with_change(|_| {});
        suffix.rotate(1..=7);
        suffix.ordinary(3);
        let journal = AdoptedJournal::store(suffix);
        let [_, before, new] = &journal.epochs[..] else {
            panic!("two epoch changes");
        };
        let chosen = journal.changes[0].preparation.as_ref().unwrap();
        assert_eq!(new.committee, chosen.committee);
        assert_eq!((before.committee.len(), new.committee.len()), (4, 7));
        assert_eq!(new.authorization.first_height, ROTATION + 1);
        assert_walks(
            &journal,
            [ROTATION - 1, ROTATION, ROTATION + 1, journal.last() - 1],
        );
    });
}

/// If the chosen seats are not ready in time, the four seats in office stay and the block at the
/// end of the epoch cancels the choice. All epoch changes of the original network but the first
/// ended in this way, so its first one after A can end so too.
#[test]
fn a_restart_walks_over_a_change_that_cancels_the_choice() {
    run_epoch_case(|| {
        let mut suffix = Suffix::with_change(|_| {});
        suffix.settle(Suffix::cancelled);
        suffix.ordinary(3);
        let journal = AdoptedJournal::store(suffix);
        let [_, before, after] = &journal.epochs[..] else {
            panic!("two epoch changes");
        };
        let chosen = journal.changes[0].preparation.as_ref().unwrap();
        assert_ne!(chosen.committee, before.committee);
        assert_eq!(after.committee, before.committee);
        assert_eq!(
            after.authorization.decision,
            ValidatorEpochDecisionV1::RetainAndCancel
        );
        assert_eq!(
            after.authorization.transition_id,
            chosen.transition_id().unwrap()
        );
        assert_eq!(after.authorization.first_height, ROTATION + 1);
        assert_walks(
            &journal,
            [ROTATION - 1, ROTATION, ROTATION + 1, journal.last() - 1],
        );
    });
}

/// The four seats that leave office at 20 could still sign blocks. Here they do, as if block 20
/// had kept them: the blocks from 21 on are valid in themselves, with a full quorum of these
/// four. Only block 20 says that seven other seats are in office.
#[test]
fn a_restart_refuses_the_seats_that_left_office() {
    run_epoch_case(|| {
        let mut suffix = Suffix::with_change(|_| {});
        let mut own = None;
        suffix.settle(|suffix, pulse| {
            own = Some(suffix.cancelled(pulse));
            suffix.activated(pulse, &keys(1..=7))
        });
        suffix.author.continue_in(own.unwrap());
        suffix.ordinary(3);
        let journal = AdoptedJournal::store(suffix);
        assert_refused(
            &journal,
            ROTATION + 1,
            "successor changes its authenticated epoch or parameter slots",
        );
    });
}

#[test]
fn a_restart_refuses_members_that_the_choosing_block_did_not_name() {
    run_epoch_case(|| {
        // The four seats in office signed this change with a full quorum, and the seven new seats are
        // valid in themselves. Only block 10 chose another one in place of the last key.
        let mut suffix = Suffix::with_change(|_| {});
        suffix.rotate((1..=6).chain([8]));
        suffix.ordinary(3);
        let journal = AdoptedJournal::store(suffix);
        assert_refused(
            &journal,
            ROTATION,
            "activation changes the frozen version, generation, credentials or beacon session",
        );
    });
}
