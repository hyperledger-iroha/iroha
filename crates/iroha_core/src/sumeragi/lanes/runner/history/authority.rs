//! Read-only authority for the merged prefix of one retired public lane.
//! A directory, a requested height and the current lane number grant no authority.

use std::{io, sync::Arc};

use iroha_data_model::block::consensus::SumeragiRootScope;
use iroha_sumeragi::{message::Qc, types::Hash32};
use std::task::Poll;

use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    sumeragi::{
        availability_schedule::AvailabilitySchedule, crypto::core_key,
        lanes::runner::LaneRunnerInputs, runtime_availability::history::retired::RetiredRead,
    },
};

pub(super) struct Authority {
    pub(super) schedule: Arc<dyn AvailabilitySchedule>,
    pub(super) merged: u64,
    tip_hash: Hash32,
    tip_result: Hash32,
}

impl Authority {
    // The immutable reader authenticates every CommitQC under the original
    // schedule. The final QC must also match Global's exact merged frontier.
    pub(super) fn matches_frontier(&self, qc: &Qc) -> bool {
        qc.instance == self.schedule.instance()
            && qc.height > 0
            && (qc.height < self.merged
                || (qc.height == self.merged
                    && qc.block_hash == self.tip_hash
                    && qc.result == self.tip_result))
    }
}

/// A single original query, owned exclusively by its job.
pub(super) struct Resolver {
    instance: Hash32,
    read: RetiredRead,
}

impl Resolver {
    pub(super) fn new(inputs: &LaneRunnerInputs, instance: Hash32) -> Self {
        Self {
            instance,
            read: RetiredRead::new(
                Arc::clone(&inputs.state),
                Arc::clone(&inputs.crypto),
                instance,
            ),
        }
    }

    pub(super) fn poll(
        &mut self,
        inputs: &LaneRunnerInputs,
    ) -> Result<Poll<Option<Authority>>, Attempt<io::Error>> {
        if inputs.state.authenticated_root_scope() != Some(SumeragiRootScope::Global)
            || inputs.state.kura().native_consensus_gate().is_closed()
            || self.instance == inputs.global_instance
        {
            return Ok(Poll::Ready(None));
        }
        let Poll::Ready(resolved) = self.read.poll()? else {
            return Ok(Poll::Pending);
        };
        let Some(authority) = resolved else {
            return Ok(Poll::Ready(None));
        };
        let key = core_key(inputs.key_pair.public_key()).map_err(io::Error::other)?;
        let merged = authority.frontier.height;
        if authority.schedule.instance() != self.instance
            || !authority
                .schedule
                .height_config(merged)?
                .is_some_and(|config| config.committee.contains(&key))
        {
            return Ok(Poll::Ready(None));
        }
        Ok(Poll::Ready(Some(Authority {
            schedule: authority.schedule,
            merged,
            tip_hash: Hash32(authority.frontier.block_hash),
            tip_result: Hash32(authority.frontier.result),
        })))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::sumeragi::crypto::BlsCrypto;
    use crate::{
        state::WorldReadOnly as _,
        sumeragi::{
            driver::{
                DriverConfig,
                traits::{Frame, Net, SendOutcome},
            },
            lanes::{
                global::AppliedWatch,
                lane_height_config, lane_policy,
                merge::{advance_retirement, paid_instruction, retirement_fixture},
                store::LaneFrameRead,
            },
            records::FileRecordStore,
            test_chain::fixture_keys,
        },
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{isi::SetParameter, parameter::Parameter};
    use iroha_model_base::topology::DataSpaceId;
    use iroha_sumeragi::types::PublicKey;
    use tempfile::TempDir;

    struct Offline;

    impl Net for Offline {
        fn send(&self, _: &PublicKey, _: &Frame) -> SendOutcome {
            SendOutcome::Rejected
        }
    }

    pub(in crate::sumeragi::lanes::runner::history) fn fixture()
    -> (LaneRunnerInputs, Hash32, TempDir) {
        let (mut chain, mut replay, stores, key, _) = retirement_fixture();
        let original = replay.state().view().world().sumeragi_lanes().lanes[0].clone();
        assert_eq!(original.dataspace, DataSpaceId::UNIVERSAL);
        assert_eq!(original.merged.height, 1);
        let instance = stores.instance(original.lane, &original.incarnation);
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
        let closing = chain.state().view().world().sumeragi_lanes().lanes[0].clone();
        let retirement = closing.retirement_height().unwrap();
        while chain.height() < retirement + 3 {
            advance_retirement(&mut chain);
        }
        replay.replay_from(&chain).unwrap();
        let lanes = replay.state().view().world().sumeragi_lanes().clone();
        assert_ne!(
            lanes.lane(original.lane).unwrap().incarnation,
            original.incarnation
        );
        stores.release_retired(&lanes);

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (_, time) = iroha_primitives::time::TimeSource::new_mock(std::time::Duration::ZERO);
        let inputs = LaneRunnerInputs {
            role: iroha_config::parameters::actual::NodeRole::Validator,
            state: Arc::clone(replay.state()),
            queue: Arc::new(crate::queue::Queue::test(
                iroha_config::parameters::actual::Queue::default(),
                &time,
            )),
            watch: Arc::new(AppliedWatch::new(
                replay.height(),
                replay.state().view().latest_block_hash(),
            )),
            stores,
            crypto: Arc::new(BlsCrypto::new()),
            net: Arc::new(Offline),
            ingress: None,
            records: Arc::new(
                FileRecordStore::open(root.join("records"), root.join("keys/installation.log"))
                    .unwrap(),
            ),
            global_instance: replay.instance(),
            bodies_dir: root.join("bodies"),
            key_pair: fixture_keys().remove(0),
            local: Default::default(),
            driver: DriverConfig::default(),
            network: replay.network_id(),
            chain_id: replay.state().chain_id_ref().to_string(),
        };
        (inputs, instance, dir)
    }

    #[test]
    fn retired_merge_authority_survives_recreation_but_cannot_authorize_its_replacement() {
        crate::sumeragi::threads::sumeragi_thread_builder("retired-lane-authority")
            .spawn(|| {
                // Pin before constructing State: the process-wide collector otherwise
                // refunds generations the fixture retired while the pool must stay full.
                let state_retirement = crossbeam_epoch::pin();
                let (mut inputs, instance, _dir) = fixture();
                let resolve = |inputs: &LaneRunnerInputs, instance| {
                    let mut resolver = Resolver::new(inputs, instance);
                    loop {
                        if let Poll::Ready(result) = resolver.poll(inputs).unwrap() {
                            break result;
                        }
                    }
                };
                let current = inputs.state.view().world().sumeragi_lanes().lanes[0].clone();
                let live = inputs.stores.instance(current.lane, &current.incarnation);
                assert_ne!(instance, live);
                assert!(resolve(&inputs, live).is_none());
                assert!(resolve(&inputs, inputs.global_instance).is_none());

                // Independently recover the actual source record from its certified
                // carrier, then authenticate the stored paid frame against that source.
                let mut original = None;
                let verified = inputs
                    .state
                    .inspect_sumeragi_lane_history(|receipt| {
                        if let Some(record) = receipt.lanes().lane(current.lane)
                            && inputs.stores.instance(record.lane, &record.incarnation) == instance
                        {
                            original = Some(record.clone());
                        }
                        Ok(())
                    })
                    .unwrap()
                    .unwrap();
                assert!(verified.is_current(&inputs.state));
                let original = original.unwrap();
                assert_eq!(original.dataspace, DataSpaceId::UNIVERSAL);
                let mut pending = Resolver::new(&inputs, instance);
                assert!(pending.poll(&inputs).unwrap().is_pending());
                let budget = inputs.state.ivm_execution_budget();
                let held = budget
                    .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
                    .unwrap();
                crate::unit_test_support::exercise_fixture_reclamation();
                assert!(matches!(pending.poll(&inputs), Err(Attempt::Deferred(_))));
                drop(held);
                drop(state_retirement);
                let bound = loop {
                    if let Poll::Ready(resolved) = pending.poll(&inputs).unwrap() {
                        break resolved.unwrap();
                    }
                };
                assert_eq!(bound.merged, 1);
                assert_eq!(bound.schedule.instance(), instance);
                assert_eq!(
                    bound.schedule.height_config(1).unwrap(),
                    Some(lane_height_config(&original).unwrap().into())
                );
                let mut frame = LaneFrameRead::open(
                    &LaneFrameRead::path(inputs.stores.root(), instance, 1),
                    1,
                    inputs.crypto.clone(),
                    inputs.state.ivm_execution_budget(),
                    bound.schedule.clone(),
                )
                .unwrap();
                let (_, mut qc) = frame.poll().unwrap();
                assert_eq!(qc.block_hash.0, original.merged.block_hash);
                assert_eq!(qc.result.0, original.merged.result);
                assert!(bound.matches_frontier(&qc));
                qc.result.0[0] ^= 1;
                assert!(!bound.matches_frontier(&qc));
                qc.result.0[0] ^= 1;
                qc.block_hash.0[0] ^= 1;
                assert!(!bound.matches_frontier(&qc));
                qc.block_hash.0[0] ^= 1;
                qc.height += 1;
                assert!(!bound.matches_frontier(&qc));
                qc.height -= 1;
                qc.instance = live;
                assert!(!bound.matches_frontier(&qc));

                let now = std::time::Instant::now();
                let mut peer = super::super::Peer::new(inputs.driver.serve, now);
                peer.authority = Some(bound);
                peer.refill(inputs.driver.serve, now + std::time::Duration::from_secs(1));
                assert!(peer.authority.is_some());
                peer.refill(inputs.driver.serve, now + std::time::Duration::from_secs(5));
                assert!(peer.authority.is_none());

                // Historical serving requires the local original committee key.
                inputs.key_pair = KeyPair::from_seed(vec![0xd7; 32], Algorithm::BlsNormal);
                assert!(resolve(&inputs, instance).is_none());
            })
            .unwrap()
            .join()
            .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
    }
}
