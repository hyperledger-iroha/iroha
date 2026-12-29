//! Certified closing and replay, evidence dependencies and exclusive physical release.

use std::num::NonZeroUsize;

use super::*;
use crate::state::StateReadOnlyWithTransactions as _;
use crate::sumeragi::{
    availability_schedule::AvailabilitySchedule,
    lanes::{
        lane_policy,
        merge::{advance_retirement, assert_original_burn, paid_instruction},
        original::LaneCutTip,
        record::{PreparedLaneWrite, original_frame, tests::fixture},
        store::{
            LaneFrameRead,
            tests::{at_height, schedule},
        },
    },
    runtime_availability::tests::npos_fixed_lane_chain_at,
    test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::{
    isi::SetParameter, parameter::Parameter, sumeragi_lanes::SumeragiLaneMerge,
};

#[test]
fn retirement_keeps_custody_and_interior_merge_dependencies_after_they_leave_the_tip() {
    let (kept_custody, kept_merge) =
        crate::sumeragi::threads::sumeragi_thread_builder("lane-retirement")
            .spawn(|| {
                let (chain, mut record, _guard) = npos_fixed_lane_chain_at(4);
                let state = chain.state();
                let mut lanes = state.view().world().sumeragi_lanes().clone();
                let mut dependencies = Dependencies {
                    floor: 12,
                    candidates: ChargedBuffer::new(4, &state.ivm_execution_budget()).unwrap(),
                };
                record.closing = Some(5);
                assert_eq!(record.retirement_height(), Some(10));
                lanes.lanes = vec![record.clone()];
                for tag in [2, 3, 4] {
                    let mut other = record.clone();
                    other.incarnation = [tag; 32];
                    other.lane = LaneId::new(tag.into());
                    lanes.lanes.push(other);
                }
                dependencies.observe(8, &lanes, None).unwrap();
                assert!(dependencies.candidates.as_slice().is_empty());
                dependencies.observe(9, &lanes, None).unwrap();
                lanes.lanes.clear();
                lanes.custody[0].retired_at = Some(10);
                dependencies.observe(10, &lanes, None).unwrap();
                dependencies.observe(11, &lanes, None).unwrap();
                lanes.custody.clear();
                // Same numeric LaneId, different creation. It cannot retain the old incarnation.
                let mut replacement = record.clone();
                replacement.incarnation = [0xa5; 32];
                replacement.lane = LaneId::new(4);
                replacement.closing = None;
                lanes.lanes.push(replacement);
                dependencies.observe(12, &lanes, None).unwrap();
                let section = SumeragiLaneMergeSection {
                    merges: vec![SumeragiLaneMerge {
                        lane: LaneId::new(2),
                        incarnation: [2; 32],
                        from: 1,
                        to: 1,
                        tip_hash: [7; 32],
                        tip_result: [8; 32],
                    }],
                    ..Default::default()
                };
                dependencies.observe(13, &lanes, Some(&section)).unwrap();
                lanes.lanes[0].incarnation = [3; 32];
                dependencies.observe(14, &lanes, None).unwrap();
                dependencies
                    .observe(15, &SumeragiLaneState::default(), None)
                    .unwrap();
                let held = |id| {
                    dependencies
                        .candidates
                        .as_slice()
                        .iter()
                        .find(|row| row.incarnation == id)
                        .unwrap()
                        .retained
                };
                assert!(held([3; 32]));
                assert!(!held([4; 32]));
                (held(record.incarnation), held([2; 32]))
            })
            .unwrap()
            .join()
            .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
    assert!(
        kept_custody,
        "the undo generation still needs original evidence ancestry"
    );
    assert!(
        kept_merge,
        "a retained interior merge still requires its exact lane frames"
    );
}

#[test]
fn bundle_release_at_the_undo_boundary_still_pins_the_original_incarnation() {
    let (undo, later) = crate::sumeragi::threads::sumeragi_thread_builder("lane-retirement-bundle")
        .spawn(|| {
            let (chain, mut record, _guard) = npos_fixed_lane_chain_at(4);
            record.closing = Some(5);
            assert_eq!(record.retirement_height(), Some(10));
            // Model the certified post-states without a separate signer custody hold.
            // A bundle keeps the original through 10, then releases it in block 11.
            let held = SumeragiLaneState {
                lanes: vec![record.clone()],
                ..Default::default()
            };
            let mut recreated = held.clone();
            let replacement = &mut recreated.lanes[0];
            replacement.incarnation = [0xa5; 32];
            replacement.closing = None;
            replacement.created_at = 11;
            replacement.active_from = 13;
            replacement.merged_at = 13;
            let retained_at = |floor| {
                let mut dependencies = Dependencies {
                    floor,
                    candidates: ChargedBuffer::new(1, &chain.state().ivm_execution_budget())
                        .unwrap(),
                };
                for height in 9..=14 {
                    let lanes = if height < 11 { &held } else { &recreated };
                    dependencies.observe(height, lanes, None).unwrap();
                }
                let [candidate] = dependencies.candidates.as_slice() else {
                    panic!("expected one closing incarnation")
                };
                assert_eq!(candidate.incarnation, record.incarnation);
                candidate.retained
            };
            (retained_at(12), retained_at(13))
        })
        .unwrap()
        .join()
        .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
    assert!(
        undo,
        "the original lane remained held until the undo generation"
    );
    assert!(
        !later,
        "only the replacement is present before the next undo generation"
    );
}

#[test]
fn certified_closing_replay_releases_only_the_original_incarnation() {
    crate::sumeragi::threads::sumeragi_thread_builder("lane-retirement")
        .spawn(|| {
            let (mut chain, mut replay, stores, key, original_tx) =
                crate::sumeragi::lanes::merge::retirement_fixture();
            let policy = lane_policy(chain.state().view().world()).unwrap().unwrap();
            let mut remove = policy.clone();
            remove.fixed.clear();
            remove.routes.clear();
            for (time, change) in [(20_000, remove), (21_000, policy)] {
                let tx = paid_instruction(
                    &chain,
                    &key,
                    SetParameter::new(Parameter::Custom(change.into_custom_parameter())).into(),
                    time - 1,
                );
                assert_eq!(chain.commit_at(time, vec![tx]), [true]);
            }
            let original = chain.state().view().world().sumeragi_lanes().lanes[0].clone();
            let retirement = original.retirement_height().expect("original closes");
            while chain.height() < retirement + 3 {
                advance_retirement(&mut chain);
            }
            replay.replay_from(&chain).unwrap();
            let state = replay.state();
            let mut dependencies = Dependencies {
                floor: retirement + 2,
                candidates: ChargedBuffer::new(2, &state.ivm_execution_budget()).unwrap(),
            };
            let verified = state
                .inspect_sumeragi_lane_history(|receipt| {
                    dependencies.observe(
                        receipt.block().header().height().get(),
                        receipt.lanes(),
                        receipt.block().lane_merge(),
                    )
                })
                .unwrap()
                .unwrap();
            assert!(verified.is_current(state));
            let current = verified.lanes().lane(original.lane).unwrap();
            assert_ne!(current.incarnation, original.incarnation);
            let [candidate] = dependencies.candidates.as_slice() else {
                panic!("exactly one retired incarnation")
            };
            assert_eq!(candidate.incarnation, original.incarnation);
            assert!(!candidate.retained);
            let instance = stores.instance(original.lane, &original.incarnation);
            let path = stores
                .root()
                .join(hex::encode(instance.0))
                .join(frame_name(1));
            let bytes = std::fs::read(&path).unwrap();
            assert!(!stores.unowned_at_startup(original.lane, &original.incarnation));
            let cut = |height| UpgradeCheckpointV1 {
                height,
                block_hash: replay
                    .kura()
                    .get_durable_block_hash(
                        NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap(),
                    )
                    .unwrap(),
            };
            // Exercise the durable-cut subroutine on this temporary test store. Production
            // additionally requires a governed boundary and authenticated non-staging restore.
            let collect = |floor| {
                let tip = state.view().native_execution_tip().unwrap();
                reclaim_verified_interval(
                    state,
                    &stores,
                    floor,
                    verified.lanes().incarnations,
                    tip,
                    state.state_view_generation(),
                )
                .unwrap();
            };
            let retained = cut(4);
            replay.kura().record_history_boundary(&retained).unwrap();
            stores.release_retired(verified.lanes());
            assert!(stores.unowned_at_startup(original.lane, &original.incarnation));
            collect(retained);
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            let released = cut(retirement + 2);
            replay.kura().record_history_boundary(&released).unwrap();
            reclaim_after_restore(state, &stores, released).unwrap();
            assert_eq!(
                std::fs::read(&path).unwrap(),
                bytes,
                "temporary staging retains history"
            );
            let reader =
                pin_history(&OwnerDirectory::open(path.parent().unwrap()).unwrap()).unwrap();
            collect(released);
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            drop(reader);
            collect(released);
            assert!(!path.exists());
            collect(released);
            advance_retirement(&mut chain);
            replay.replay_from(&chain).unwrap();
            assert_eq!(
                replay.committed(chain.height()).result(),
                chain.committed(chain.height()).result()
            );
            assert!(
                replay
                    .state()
                    .view()
                    .has_entrypoint(original_tx.hash_as_entrypoint())
            );
            assert_original_burn(replay.state());
            assert!(
                !path.exists(),
                "suffix replay must not reopen the expired incarnation"
            );
        })
        .unwrap()
        .join()
        .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
}

#[test]
fn retirement_resumes_a_certified_prefix_after_releasing_the_upper_frame() {
    crate::sumeragi::threads::sumeragi_thread_builder("lane-retirement-prefix")
        .spawn(|| {
            let config = TestChainConfig::new(crate::state::World::new(), 1_000);
            let mut chain = CertifiedTestChain::start(config).unwrap();
            chain.commit(Vec::new());
            chain.commit(Vec::new());
            let kura = chain.kura();
            let floor = UpgradeCheckpointV1 {
                height: 2,
                block_hash: kura
                    .get_durable_block_hash(NonZeroUsize::new(2).unwrap())
                    .unwrap(),
            };
            kura.record_history_boundary(&floor).unwrap();
            // Fund two small frames around a larger one. A real allocation
            // refusal at height two must leave a readable, contiguous prefix.
            let (first, qc, source, small, crypto) = fixture(1025);
            let (large, _, _, big, _) = fixture(1 << 20);
            let (second, second_qc) =
                at_height(&large, &qc, &source, &big, &crypto, 2, qc.block_hash);
            let (third, third_qc) = at_height(
                &first,
                &second_qc,
                &source,
                &small,
                &crypto,
                3,
                second_qc.block_hash,
            );
            let root = kura
                .store_root()
                .join("lanes")
                .join(hex::encode(source.instance().0));
            let directory = OwnerDirectory::open_or_create(&root).unwrap();
            let lock = super::super::lock_instance(&directory).unwrap();
            let mut middle_size = 0;
            for (body, certificate, budget) in [
                (first, qc, &small),
                (second, second_qc.clone(), &big),
                (third, third_qc, &small),
            ] {
                let height = certificate.height;
                let mut prepared = PreparedLaneWrite::new(body, certificate);
                let bytes = prepared.prepare(budget).unwrap();
                if height == 2 {
                    middle_size = bytes.len();
                }
                directory
                    .write_private_atomic(
                        frame_name(height),
                        bytes,
                        iroha_fs::PublishMode::CreateNew,
                    )
                    .unwrap();
            }
            drop(lock);
            let authority = LaneStoreAuthority {
                schedule: schedule(&source),
            };
            let crypto: SharedCrypto = Arc::new(crypto);
            let constrained = AllocationBudget::new(middle_size - 1);
            assert!(remove_released_frames(
                kura, &floor, &directory, &authority, &crypto, &constrained,
            ).is_err());
            assert_eq!(constrained.reserved_bytes(), 0);
            drop(directory);
            assert!(!root.join(frame_name(3)).exists());
            let mut reader = LaneFrameRead::open(
                &root.join(frame_name(2)),
                2,
                crypto.clone(),
                small.clone(),
                schedule(&source),
            )
            .unwrap();
            assert_eq!(reader.poll().unwrap().1, second_qc);
            let reopened = OwnerDirectory::open(&root).unwrap();
            let resume =
                || remove_released_frames(kura, &floor, &reopened, &authority, &crypto, &small);
            assert!(resume().is_err());
            assert!(root.join(frame_name(1)).exists() && root.join(frame_name(2)).exists());
            drop(reader);
            resume().unwrap();
            assert!(!root.join(frame_name(1)).exists() && !root.join(frame_name(2)).exists());
            assert!(root.join(LOCK_NAME).exists());
        })
        .unwrap()
        .join()
        .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
}

#[test]
fn interrupted_frame_reclamation_waits_for_readers_and_rejects_misplaced_frames() {
    let pinned = crate::sumeragi::threads::sumeragi_thread_builder("lane-retirement")
        .spawn(|| {
            use crate::state::World;
            let config = || TestChainConfig::new(World::new(), 1_000);
            let mut chain = CertifiedTestChain::start(config()).unwrap();
            chain.commit(Vec::new());
            chain.commit(Vec::new());
            let kura = chain.kura();
            let floor = UpgradeCheckpointV1 {
                height: 2,
                block_hash: kura
                    .get_durable_block_hash(NonZeroUsize::new(2).unwrap())
                    .unwrap(),
            };
            let (body, qc, source, budget, crypto) = fixture(1025);
            let mut prepared = PreparedLaneWrite::new(body, qc.clone());
            let bytes = prepared.prepare(&budget).unwrap();
            let directory = OwnerDirectory::open_or_create(
                kura.store_root()
                    .join("lanes")
                    .join(hex::encode(source.instance().0)),
            )
            .unwrap();
            let lock = super::super::lock_instance(&directory).unwrap();
            let name = frame_name(1);
            directory
                .write_private_atomic(&name, bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
            let path = directory.path().join(&name);
            let authority = LaneStoreAuthority {
                schedule: schedule(&source),
            };
            let crypto: SharedCrypto = Arc::new(crypto);
            let release =
                || remove_released_frames(kura, &floor, &directory, &authority, &crypto, &budget);
            assert!(release().is_err());
            drop(lock);
            assert!(
                release().is_err(),
                "a supplied height grants no durable release"
            );
            kura.record_history_boundary(&floor).unwrap();
            let mut reader =
                LaneFrameRead::open(&path, 1, crypto.clone(), budget.clone(), schedule(&source))
                    .unwrap();
            if release().is_ok() {
                return false;
            }
            assert_eq!(reader.poll().unwrap().1, qc);
            drop(reader);
            // An interrupted top-down sweep leaves a contiguous prefix. A hole or unknown
            // name cannot be interpreted as a successful interrupted deletion.
            directory
                .write_private_atomic(frame_name(3), bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
            assert!(release().is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            directory.remove_private(frame_name(3)).unwrap();
            directory
                .write_private_atomic(frame_name(2), bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
            assert!(
                release().is_err(),
                "a valid signed frame at the wrong height cannot be removed"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            directory.remove_private(frame_name(2)).unwrap();
            release().unwrap();
            assert!(!path.exists());
            assert!(directory.path().join(LOCK_NAME).exists());
            release().unwrap();
            let orphan = frame_name(2);
            directory
                .write_private_atomic(&orphan, bytes, iroha_fs::PublishMode::CreateNew)
                .unwrap();
            let unpinned = LaneFrameRead::open(
                &directory.path().join(&orphan),
                2,
                crypto.clone(),
                budget.clone(),
                schedule(&source),
            );
            assert!(matches!(unpinned, Err(e) if e.kind() == io::ErrorKind::InvalidData));
            release().unwrap();
            assert_eq!(std::fs::read(directory.path().join(orphan)).unwrap(), bytes);
            true
        })
        .unwrap()
        .join()
        .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
    assert!(
        pinned,
        "an independent inspection must retain every original frame"
    );
}

#[test]
fn archived_lane_frames_survive_every_retirement() {
    let kept = crate::sumeragi::threads::sumeragi_thread_builder("lane-retirement-archive")
        .spawn(|| {
            let config = TestChainConfig::new(crate::state::World::new(), 1_000);
            let mut chain = CertifiedTestChain::start(config).unwrap();
            chain.commit(Vec::new());
            chain.commit(Vec::new());
            let kura = chain.kura();
            let floor = UpgradeCheckpointV1 {
                height: 2,
                block_hash: kura
                    .get_durable_block_hash(NonZeroUsize::new(2).unwrap())
                    .unwrap(),
            };
            kura.record_history_boundary(&floor).unwrap();
            let (body, qc, source, budget, crypto) = fixture(1025);
            let cut = LaneCutTip {
                height: 1,
                block_hash: qc.block_hash,
                result: qc.result,
            };
            let mut prepared = PreparedLaneWrite::new(body, qc);
            let current = prepared.prepare(&budget).unwrap();
            let original = original_frame(current);
            let directory = OwnerDirectory::open_or_create(
                kura.store_root()
                    .join("lanes")
                    .join(hex::encode(source.instance().0)),
            )
            .unwrap();
            drop(super::super::lock_instance(&directory).unwrap());
            directory
                .write_private_atomic(frame_name(1), &original, iroha_fs::PublishMode::CreateNew)
                .unwrap();
            let crypto: SharedCrypto = Arc::new(crypto);
            let release = |cut| {
                let authority = LaneStoreAuthority {
                    schedule: Arc::new(Archived {
                        schedule: schedule(&source),
                        cut,
                    }),
                };
                remove_released_frames(kura, &floor, &directory, &authority, &crypto, &budget)
            };
            let path = directory.path().join(frame_name(1));
            release(Some(cut)).unwrap();
            if !path.exists() {
                return false;
            }
            assert_eq!(std::fs::read(&path).unwrap(), original);
            // Control: the same release removes a retired lane that has no archived block.
            std::fs::write(&path, current).unwrap();
            release(None).unwrap();
            assert!(!path.exists());
            true
        })
        .unwrap()
        .join()
        .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
    assert!(kept, "a retired lane must keep its archived frames");
}

struct Archived {
    schedule: Arc<dyn AvailabilitySchedule>,
    cut: Option<LaneCutTip>,
}
impl AvailabilitySchedule for Archived {
    fn instance(&self) -> iroha_sumeragi::types::Hash32 {
        self.schedule.instance()
    }
    fn height_config(
        &self,
        height: u64,
    ) -> Result<
        Option<iroha_sumeragi::availability::SourceConfig>,
        crate::execution_attempt::ExecutionAttemptError<io::Error>,
    > {
        self.schedule.height_config(height)
    }
    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.cut
    }
}
