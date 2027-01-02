//! One verified walk serves every lane and every later block, and never answers from changed bytes.

use super::*;
use crate::{
    state::{NativeExecutionProjectionV1, WorldReadOnly},
    sumeragi::{
        certified_chain::relation_counts,
        crypto::BlsCrypto,
        lanes::{
            lane_height_config, lane_policy,
            merge::{NoLanes, advance_retirement, paid_instruction, retirement_fixture},
        },
        runtime_availability::{NativeLaneStoreAuthorities, tests::fixed_lane_chain_with_config},
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_data_model::{
    block::consensus::ExecKv,
    isi::SetParameter,
    parameter::Parameter,
    sumeragi_lanes::{SumeragiLanePolicy, SumeragiLaneRecord},
};
use std::{io, path::PathBuf, sync::Arc};

/// Add lanes 8 and 9 beside lane 7 of the signed genesis.
fn add_siblings(config: &mut TestChainConfig) {
    for parameter in &mut config.genesis_parameters {
        if let Parameter::Custom(custom) = parameter
            && let Some(decoded) = SumeragiLanePolicy::from_custom_parameter(custom)
        {
            let mut policy = decoded.unwrap();
            for lane in [8, 9] {
                let mut sibling = policy.fixed[0].clone();
                sibling.lane = LaneId::new(lane);
                policy.fixed.push(sibling);
            }
            *custom = policy.into_custom_parameter();
            return;
        }
    }
    panic!("the signed genesis fixture must contain its lane policy");
}

fn add_siblings_to_another_chain(config: &mut TestChainConfig) {
    config.genesis_time_ms += 1_000;
    add_siblings(config);
}

fn record(chain: &CertifiedTestChain, lane: u32) -> SumeragiLaneRecord {
    chain
        .state()
        .view()
        .world()
        .sumeragi_lanes()
        .lane(LaneId::new(lane))
        .unwrap()
        .clone()
}

fn three_lanes(
    height: u64,
    configure: fn(&mut TestChainConfig),
) -> (
    CertifiedTestChain,
    [SumeragiLaneRecord; 3],
    crossbeam_epoch::Guard,
) {
    let (chain, _, epoch) =
        fixed_lane_chain_with_config(height, None, Arc::new(NoLanes), configure);
    let records = [7, 8, 9].map(|lane| record(&chain, lane));
    (chain, records, epoch)
}

fn provider(chain: &CertifiedTestChain) -> NativeLaneStoreAuthorities {
    NativeLaneStoreAuthorities::new(Arc::clone(chain.state()), Arc::new(BlsCrypto::new()))
}

/// Look one active lane up, check its whole answer, and name the certificates this has verified.
fn look_up(provider: &NativeLaneStoreAuthorities, record: &SumeragiLaneRecord) -> Vec<u64> {
    let (found, counts) =
        relation_counts::measure(|| provider.historical_record(record.lane, record.incarnation));
    let owner = found.unwrap().expect("the lane is active");
    assert_eq!(owner.lane(), record.lane);
    assert_eq!(owner.created_at(), record.created_at);
    assert_eq!(owner.config(), &lane_height_config(record).unwrap());
    counts.qcs
}

fn refusal(provider: &NativeLaneStoreAuthorities, record: &SumeragiLaneRecord) -> io::ErrorKind {
    provider
        .historical_record(record.lane, record.incarnation)
        .err()
        .expect("changed bytes cannot give an authority")
        .io_kind()
}

/// Change the archived context of `height`. The file stays well formed. Returns what restores
/// the original.
fn change_context(
    chain: &CertifiedTestChain,
    height: u64,
    change: impl FnOnce(&mut NativeExecutionProjectionV1),
) -> (PathBuf, Vec<u8>) {
    let path = chain
        .kura()
        .store_root()
        .join("native-contexts")
        .join(format!(
            "{height:020}-{}.nrt",
            hex::encode(chain.committed(height).block().hash().as_ref())
        ));
    let original = std::fs::read(&path).unwrap();
    let mut changed: NativeExecutionProjectionV1 = norito::decode_canonical(&original).unwrap();
    change(&mut changed);
    std::fs::write(&path, norito::encode_canonical(&changed).unwrap()).unwrap();
    (path, original)
}

#[test]
fn one_walk_answers_for_every_lane_and_a_new_block_costs_one_certificate() {
    let (mut chain, [first, second, third], _epoch) = three_lanes(4, add_siblings);
    let provider = provider(&chain);
    assert_eq!(look_up(&provider, &first), [2, 3, 4]);
    assert!(look_up(&provider, &second).is_empty());
    assert!(look_up(&provider, &first).is_empty());
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    assert_eq!(look_up(&provider, &third), [5, 6]);
    assert!(look_up(&provider, &second).is_empty());
}

#[test]
fn a_block_that_arrives_during_a_lookup_does_not_restart_the_walk() {
    let (mut chain, [first, second, _], _epoch) = three_lanes(4, add_siblings);
    let budget = chain.state().ivm_execution_budget();
    let limit = budget.limit_bytes();
    let provider = provider(&chain);
    // The refused lookup keeps the old cut, as a long walk does while the chain goes on.
    budget.set_limit_bytes(budget.reserved_bytes());
    assert_eq!(refusal(&provider, &first), io::ErrorKind::WouldBlock);
    budget.set_limit_bytes(limit);
    chain.commit(Vec::new());
    let (stale, counts) =
        relation_counts::measure(|| provider.historical_record(first.lane, first.incarnation));
    let stale = stale.err().expect("the captured publication is stale");
    assert_eq!(stale.io_kind(), io::ErrorKind::WouldBlock);
    assert!(stale.to_string().contains("publication changed"));
    assert_eq!(counts.qcs, [2, 3, 4]);
    assert_eq!(look_up(&provider, &first), [5]);
    assert!(look_up(&provider, &second).is_empty());
}

/// Spend one turn of the follower and name the certificates it has verified.
fn follow(provider: &NativeLaneStoreAuthorities, lag: u64, turn: u64) -> Vec<u64> {
    let (outcome, counts) = relation_counts::measure(|| provider.follow_within(lag, turn));
    outcome.unwrap();
    counts.qcs
}

#[test]
fn a_followed_prefix_leaves_a_later_lane_only_the_last_blocks() {
    let (mut chain, [first, second, third], _epoch) = three_lanes(4, add_siblings);
    let provider = provider(&chain);
    assert!(
        follow(&provider, 1, 3).is_empty(),
        "without a lookup there is no prefix to follow"
    );
    assert_eq!(look_up(&provider, &first), [2, 3, 4]);
    for _ in 0..5 {
        chain.commit(Vec::new());
    }
    assert!(follow(&provider, 6, 3).is_empty(), "the prefix is near");
    assert_eq!(follow(&provider, 5, 3), [5, 6, 7]);
    // A lookup finishes the open turn and loses nothing of it.
    assert_eq!(look_up(&provider, &second), [8, 9]);
    chain.commit(Vec::new());
    assert_eq!(follow(&provider, 1, 3), [10]);
    assert!(provider.scan.lock().is_none());
    assert_eq!(provider.prefix.lock().as_ref().unwrap().lanes.0.len(), 3);
    assert!(look_up(&provider, &third).is_empty());
}

#[test]
fn a_follower_that_meets_changed_bytes_keeps_nothing() {
    let (mut chain, [first, ..], _epoch) = three_lanes(4, add_siblings);
    let provider = provider(&chain);
    assert_eq!(look_up(&provider, &first), [2, 3, 4]);
    chain.commit(Vec::new());
    // A turn reads no context a second time. It compares the lanes with the certified result.
    let (path, original) = change_context(&chain, 5, |context| {
        context.lanes.lanes[0].rescued += 1;
    });
    let error = provider.follow_within(1, 3).unwrap_err();
    assert_eq!(error.io_kind(), io::ErrorKind::InvalidData);
    assert!(provider.scan.lock().is_none() && provider.prefix.lock().is_none());
    std::fs::write(path, original).unwrap();
    assert_eq!(look_up(&provider, &first), [2, 3, 4, 5]);
}

#[test]
fn an_unknown_lane_gets_no_authority_and_leaves_no_row() {
    let (mut chain, [first, ..], _epoch) = three_lanes(4, add_siblings);
    let provider = provider(&chain);
    for (lane, incarnation) in [
        (LaneId::new(99), [99; 32]),
        // The real incarnation under the number of another lane is unknown as well.
        (LaneId::new(99), first.incarnation),
    ] {
        assert!(
            provider
                .historical_record(lane, incarnation)
                .unwrap()
                .is_none()
        );
        assert_eq!(provider.prefix.lock().as_ref().unwrap().lanes.0.len(), 3);
    }
    chain.commit(Vec::new());
    assert_eq!(look_up(&provider, &first), [5]);
}

#[test]
fn a_continued_walk_rejects_changed_contexts_and_keeps_nothing() {
    for height in [1, 4] {
        let (chain, [first, second, _], _epoch) = three_lanes(4, add_siblings);
        let provider = provider(&chain);
        assert_eq!(look_up(&provider, &first), [2, 3, 4]);
        // Height 1 holds the creation of the lanes, and height 4 is the tip with their custody.
        // The walk compares the lanes alone, so the second read has to catch any other write.
        let (path, original) = change_context(&chain, height, |context| {
            context.ordinary_writes.push(ExecKv {
                key: b"substituted-after-the-walk".to_vec(),
                value: vec![1],
            });
        });
        assert_eq!(refusal(&provider, &second), io::ErrorKind::InvalidData);
        assert!(provider.scan.lock().is_none());
        assert!(
            provider.prefix.lock().is_none(),
            "a refused history leaves no verified prefix"
        );
        std::fs::write(path, original).unwrap();
        assert_eq!(look_up(&provider, &second), [2, 3, 4]);
    }
}

#[test]
fn a_prefix_of_another_chain_or_tip_is_never_continued() {
    let (other, [foreign, ..], _other_epoch) = three_lanes(4, add_siblings_to_another_chain);
    for height in [3, 4, 5] {
        let (chain, [first, ..], _epoch) = three_lanes(height, add_siblings);
        assert_ne!(chain.network_id(), other.network_id());
        let elsewhere = provider(&other);
        assert_eq!(look_up(&elsewhere, &foreign), [2, 3, 4]);
        let provider = provider(&chain);
        *provider.prefix.lock() = elsewhere.prefix.lock().take();
        assert_eq!(
            look_up(&provider, &first),
            (2..=height).collect::<Vec<_>>(),
            "the lookup verifies its own chain from genesis"
        );
    }
}

#[test]
fn an_unfit_lane_makes_its_own_walk_and_leaves_the_others_their_prefix() {
    let (chain, [first, second, third], _epoch) = three_lanes(4, add_siblings);
    let provider = provider(&chain);
    assert_eq!(look_up(&provider, &first), [2, 3, 4]);
    {
        let mut prefix = provider.prefix.lock();
        let lanes = &mut prefix.as_mut().unwrap().lanes;
        let index = lanes.position(second.lane, &second.incarnation).unwrap();
        lanes.0[index].unfit = true;
    }
    assert_eq!(look_up(&provider, &second), [2, 3, 4]);
    assert!(look_up(&provider, &third).is_empty());
}

#[test]
fn a_lane_without_its_creation_carrier_is_unfit_and_the_others_are_not() {
    let (chain, [first, second, _], _epoch) = three_lanes(4, add_siblings);
    let mut lanes = chain.state().view().world().sumeragi_lanes().clone();
    let late = lanes.lane_mut(second.lane).unwrap();
    late.created_at = 2;
    late.active_from = 4;
    let genesis = chain.committed(1);
    let carrier = LaneCarrier {
        network: chain.network_id(),
        height: 1,
        hash: genesis.block().hash(),
        ordinary_root: Hash::new(b"scalar of a hand-made carrier"),
    };
    let mut followed = FollowedLanes::default();
    let nobody = LaneSelection::new(LaneId::new(99), [99; 32]);
    // The same carrier twice, as after a local refusal behind the observation.
    for _ in 0..2 {
        followed.observe(carrier, &lanes, &nobody);
        assert_eq!(followed.0.len(), 3);
        for lane in &followed.0 {
            let unfit = lane.selected.is_for(second.lane, &second.incarnation);
            assert_eq!(lane.unfit, unfit);
            assert_eq!(lane.created.is_some(), !unfit);
        }
    }
    assert!(followed.position(first.lane, &first.incarnation).is_some());
}

#[test]
fn lanes_that_retire_and_open_later_are_answered_as_by_a_walk_from_genesis() {
    crate::sumeragi::threads::sumeragi_thread_builder("lane-prefix")
        .spawn(|| {
            let (mut chain, _replay, _stores, key, _) = retirement_fixture();
            let original = chain.state().view().world().sumeragi_lanes().lanes[0].clone();
            let kept = provider(&chain);
            let walked = chain.height();
            assert_eq!(look_up(&kept, &original), (2..=walked).collect::<Vec<_>>());
            let policy = lane_policy(chain.state().view().world()).unwrap().unwrap();
            let mut remove = policy.clone();
            remove.fixed.clear();
            remove.routes.clear();
            for (time, change) in [(20_000, remove), (21_000, policy)] {
                let change = paid_instruction(
                    &chain,
                    &key,
                    SetParameter::new(Parameter::Custom(change.into_custom_parameter())).into(),
                    time - 1,
                );
                assert_eq!(chain.commit_at(time, vec![change]), [true]);
            }
            let closing = chain.state().view().world().sumeragi_lanes().lanes[0].clone();
            let retirement = closing.retirement_height().unwrap();
            while chain.height() < retirement + 3 {
                advance_retirement(&mut chain);
            }
            let replacement = record(&chain, original.lane.as_u32());
            assert_ne!(replacement.incarnation, original.incarnation);
            assert_eq!(
                look_up(&kept, &replacement),
                (walked + 1..=chain.height()).collect::<Vec<_>>(),
                "a lane that opened after the first walk needs only the later carriers"
            );
            // The retired incarnation keeps its original history and nothing of the new one.
            let fresh = provider(&chain);
            assert_eq!(
                look_up(&fresh, &original),
                (2..=chain.height()).collect::<Vec<_>>()
            );
            assert!(look_up(&kept, &original).is_empty());
            assert!(look_up(&fresh, &replacement).is_empty());
        })
        .unwrap()
        .join()
        .unwrap_or_else(|reason| std::panic::resume_unwind(reason));
}
