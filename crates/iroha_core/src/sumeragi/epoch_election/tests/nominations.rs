//! Reconciled primary-lane election fixtures with real validator keys and escrow.

use super::*;
use iroha_data_model::nexus::PublicLaneUnbonding;

fn activate_weighted_election(world: &World) {
    crate::runtime::activate_additions_for_testing(
        world,
        crate::runtime::catalog::additions::NPOS_ELECTION.module,
    )
    .expect("activate the compiled NPoS election definition");
}

fn nominate(
    world: &mut World,
    asset: &AssetId,
    candidate: &KeyPair,
    owner: u8,
    amount: u64,
    first: u64,
) {
    let amount = Quantity::from(amount);
    let owner = AccountId::new(
        KeyPair::from_seed(vec![owner; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let (id, account) = Account::new(owner.clone()).build(&owner).into_key_value();
    world.accounts.insert(id, account);
    let validator = AccountId::new(candidate.public_key().clone());
    let key = (LaneId::SINGLE, validator.clone());
    let mut record = world
        .public_lane_validators
        .view()
        .get(&key)
        .unwrap()
        .clone();
    let terms = crate::smartcontracts::isi::staking::tests::delegation_fixture_terms();
    record.metadata = terms.clone();
    record.total_stake = record.total_stake.checked_add(&amount).unwrap();
    world
        .public_lane_stake_custody
        .insert(key.clone(), (asset.clone(), record.total_stake.clone()));
    world.public_lane_validators.insert(key, record);
    world.public_lane_stake_shares.insert(
        (LaneId::SINGLE, validator.clone(), owner.clone()),
        PublicLaneStakeShare {
            lane_id: LaneId::SINGLE,
            validator,
            staker: owner,
            lots: [(first, amount.clone())].into(),
            bonded: amount.clone(),
            pending_unbonds: BTreeMap::new(),
            metadata: terms,
        },
    );
    let reserve = world
        .public_lane_stake_reserves
        .view()
        .get(asset)
        .unwrap()
        .checked_add(&amount)
        .unwrap();
    world
        .public_lane_stake_reserves
        .insert(asset.clone(), reserve.clone());
    let (id, value) = Asset::new(asset.clone(), reserve).into_key_value();
    world.assets.insert(id, value);
}

fn winners(world: &World, policy: &ValidatorElectionPolicyV1, seed: u8) -> Vec<PeerId> {
    let view = world.view();
    let budget = AllocationBudget::new(1 << 20);
    let source = CheckedElectionView::new(&view, policy, &budget).unwrap();
    let baseline = budget.reserved_bytes();
    budget.set_limit_bytes(baseline);
    assert!(matches!(
        source.select(Algorithm::BlsNormal, network(), 1, [seed; 32], 21, 30, None),
        Err(Attempt::Rejected(BoundaryCaptureError::Admission(_)))
    ));
    budget.set_limit_bytes(1 << 20);
    let elected = source
        .select(Algorithm::BlsNormal, network(), 1, [seed; 32], 21, 30, None)
        .unwrap();
    assert_eq!(budget.reserved_bytes(), baseline);
    drop(source);
    assert_eq!(budget.reserved_bytes(), 0);
    elected
        .seats()
        .map(|seat| seat.record.peer_id.clone())
        .collect()
}

#[test]
fn baseline_uses_seed_rank_until_the_weighted_election_is_selected() {
    let parameters = SumeragiNposParameters {
        min_self_bond: 10_u64.into(),
        min_nomination_bond: Quantity::one(),
        max_validators: 7,
        epoch_length_blocks: NonZeroU64::new(10).unwrap(),
        evidence_horizon_blocks: 1,
        slashing_delay_blocks: 1,
        ..Default::default()
    };
    let (mut world, policy, keys, asset) = custody_pool_with_policy(keys(8), parameters, 10);
    let mut ranked = keys
        .iter()
        .map(|key| PeerId::new(key.public_key().clone()))
        .collect::<Vec<_>>();
    ranked.sort_by_cached_key(|peer| {
        (
            validator_seat_rank(network(), 1, 3, [7; 32], peer).unwrap(),
            peer.clone(),
        )
    });
    let omitted = ranked.pop().unwrap();
    let nominee = keys
        .iter()
        .find(|key| key.public_key() == omitted.public_key())
        .unwrap();
    let displaced = ranked.last().unwrap().clone();
    ranked.sort();
    let baseline = |world: &World| {
        let view = world.view();
        let budget = AllocationBudget::new(1 << 20);
        let source = CheckedElectionView::new(&view, &policy, &budget).unwrap();
        let capture = budget.reserved_bytes();
        // The baseline requires no pool-sized solver backing after capture.
        budget.set_limit_bytes(capture);
        let picked = source
            .select(Algorithm::BlsNormal, network(), 1, [7; 32], 21, 30, None)
            .unwrap();
        let actual = picked
            .seats()
            .map(|seat| seat.record.peer_id.clone())
            .collect::<Vec<_>>();
        assert_eq!(actual, ranked);
        drop(source);
        assert_eq!(budget.reserved_bytes(), 0);
        capture
    };
    let before = baseline(&world);
    nominate(&mut world, &asset, nominee, 70, 1_000, 21);
    assert_eq!(
        baseline(&world),
        before,
        "baseline never indexes nominations"
    );

    activate_weighted_election(&world);
    let weighted = winners(&world, &policy, 7);
    assert_eq!(weighted.len(), 7);
    assert!(weighted.contains(&omitted));
    assert!(!weighted.contains(&displaced));
}

#[test]
fn overlapping_nomination_tranches_change_the_seventh_seat() {
    for (shared, loser) in [(true, 5), (false, 7)] {
        for reverse in [false, true] {
            let (mut world, policy, keys, asset) = custody_pool(8);
            activate_weighted_election(&world);
            // Four independent leaders, then A and B, then C and D.
            // After A wins, B costs (1 + 6/20)/16 > 1/13 if the owner is shared.
            // A separate nomination instead gives B the lower score 1/16.
            let mut nominations = [
                (0, 30, 20),
                (1, 31, 20),
                (2, 32, 20),
                (3, 33, 20),
                (4, 40, 10),
                (5, if shared { 40 } else { 41 }, 6),
                (6, 42, 5),
                (7, 43, 3),
            ];
            if reverse {
                nominations.reverse();
            }
            for (i, owner, amount) in nominations {
                nominate(&mut world, &asset, &keys[i], owner, amount, 21);
            }
            let expected = keys
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != loser)
                .map(|(_, pair)| PeerId::new(pair.public_key().clone()))
                .collect::<Vec<_>>();
            for seed in [7, 29] {
                assert_eq!(winners(&world, &policy, seed), expected);
            }
        }
    }
}

#[test]
fn only_effective_lots_meeting_the_frozen_floor_move_a_seat() {
    let (mut world, mut policy, keys, asset) = custody_pool(8);
    activate_weighted_election(&world);
    let original = winners(&world, &policy, 7);
    let omitted = keys
        .iter()
        .find(|pair| !original.contains(&PeerId::new(pair.public_key().clone())))
        .unwrap();
    nominate(&mut world, &asset, omitted, 70, 10, 22);
    assert_eq!(winners(&world, &policy, 7), original);
    let (key, mut share) = world
        .public_lane_stake_shares
        .view()
        .iter()
        .find(|(key, _)| key.1 != key.2)
        .map(|(key, share)| (key.clone(), share.clone()))
        .unwrap();
    share.lots = [(21, 1_u64.into()), (22, 9_u64.into())].into();
    world
        .public_lane_stake_shares
        .insert(key.clone(), share.clone());
    policy.min_nomination_bond = 2_u64.into();
    assert_eq!(winners(&world, &policy, 7), original);
    policy.min_nomination_bond = Quantity::one();
    assert_ne!(winners(&world, &policy, 7), original);
    share.bonded = 9_u64.into();
    share.lots.remove(&21);
    let request_id = Hash::new(b"pending nomination");
    share.pending_unbonds.insert(
        request_id,
        PublicLaneUnbonding {
            request_id,
            amount: Quantity::one(),
            lots: [(21, Quantity::one())].into(),
            release_at_ms: 1,
            slashable_through_height: 30,
            liability_release_height: 32,
        },
    );
    let binding = (key.0, key.1.clone());
    let mut record = world
        .public_lane_validators
        .view()
        .get(&binding)
        .unwrap()
        .clone();
    record.total_stake = 19_u64.into();
    world.public_lane_validators.insert(binding, record);
    world.public_lane_stake_shares.insert(key, share);
    assert_eq!(winners(&world, &policy, 7), original);
}

#[test]
fn compact_election_matches_explicit_unit_ballots_across_overlapping_graphs() {
    use crypto_bigint::{U576, U2048};
    // Independent oracle for small integer XOR inputs. Expand one virtual ballot
    // per whole XOR and charge the newly elected seat to every approving ballot.
    for seed in 1_u8..=12 {
        let (mut world, policy, keys, asset) = custody_pool(8);
        activate_weighted_election(&world);
        let peers = keys
            .iter()
            .map(|k| PeerId::new(k.public_key().clone()))
            .collect::<Vec<_>>();
        let mut ballots = Vec::<(u8, U2048)>::new();
        for seat in 0..8 {
            ballots.extend([(1 << seat, U2048::ZERO); 10]);
        }
        for owner in 0_u8..4 {
            let amounts = std::array::from_fn::<u8, 8, _>(|i| {
                let input = [seed, owner, u8::try_from(i).unwrap()];
                let digest: [u8; 32] = Hash::new(input).into();
                digest[0] % 6
            });
            for (i, amount) in amounts.iter().copied().enumerate() {
                if amount > 0 {
                    nominate(&mut world, &asset, &keys[i], owner + 80, amount.into(), 1);
                }
            }
            for level in 1..=*amounts.iter().max().unwrap() {
                let mask = amounts
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| **a >= level)
                    .fold(0_u8, |mask, (i, _)| mask | (1 << i));
                ballots.push((mask, U2048::ZERO));
            }
        }
        let mut selected = 0_u8;
        for _ in 0..7 {
            let (score, _, _, winner) = peers
                .iter()
                .enumerate()
                .filter(|(i, _)| selected & (1 << i) == 0)
                .map(|(i, peer)| {
                    let mut dividend = U2048::ONE.shl_vartime(1152);
                    let mut support = 0_u64;
                    for &(approved, load) in &ballots {
                        if approved & (1 << i) != 0 {
                            support += 1_000_000_000;
                            dividend += load
                                .checked_mul(&U576::from_u64(1_000_000_000))
                                .into_option()
                                .unwrap();
                        }
                    }
                    let divisor = U576::from_u64(support).to_nz_vartime().unwrap();
                    let (q, r) = dividend.div_rem_vartime(&divisor);
                    let score = if r == U576::ZERO { q } else { q + U2048::ONE };
                    let rank = validator_seat_rank(network(), 1, 3, [seed; 32], peer).unwrap();
                    (score, rank, peer, i)
                })
                .min()
                .unwrap();
            selected |= 1 << winner;
            for (approved, load) in &mut ballots {
                if *approved & (1 << winner) != 0 {
                    *load = score;
                }
            }
        }
        let expected = peers
            .into_iter()
            .enumerate()
            .filter(|(i, _)| selected & (1 << i) != 0)
            .map(|(_, peer)| peer)
            .collect::<Vec<_>>();
        assert_eq!(winners(&world, &policy, seed), expected, "seed {seed}");
    }
}

#[test]
fn eight_bonded_candidates_freeze_seven_then_activate_with_equal_votes() {
    use crate::{
        beacon::{
            GlobalThresholdBeaconPartialSignerV1, GlobalThresholdBeaconPulseAggregatorV1,
            RetainedFinalizedGlobalThresholdBeaconSessionV1,
            global_threshold_beacon_roster_hash_v1,
            prepared_session_and_signers_fixture_for_keys_v1,
            prove_global_threshold_beacon_seat_readiness_v1,
        },
        sumeragi::schedule::{
            ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig,
            ScheduledSlot,
        },
    };
    use iroha_data_model::{
        consensus::GlobalThresholdBeaconDkgSessionV1,
        nexus::{ValidatorCommitteeCredentialsV1, ValidatorCommitteeSeatReadinessV1},
        sumeragi::epoch::ValidatorEpochDecisionV1,
    };
    use iroha_sumeragi::types::quorum;

    // Both cuts consume signed BLS pulses from the same four incumbent custodians.
    let budget = AllocationBudget::new(64 << 20);
    let founders = keys(4);
    let parameters = SumeragiNposParameters {
        min_self_bond: 10_u64.into(),
        min_nomination_bond: Quantity::one(),
        max_validators: 7,
        epoch_length_blocks: NonZeroU64::new(10).unwrap(),
        evidence_horizon_blocks: 1,
        slashing_delay_blocks: 1,
        ..Default::default()
    };
    let (mut world, policy, all, asset) = custody_pool_with_policy(keys(8), parameters, 10);
    activate_weighted_election(&world);
    let newcomers = all
        .iter()
        .filter(|pair| {
            !founders
                .iter()
                .any(|key| key.public_key() == pair.public_key())
        })
        .collect::<Vec<_>>();
    for (owner, founder) in (30..34).zip(&founders) {
        nominate(&mut world, &asset, founder, owner, 20, 1);
    }
    for (i, owner, amount) in [(0, 40, 10), (1, 40, 6), (2, 42, 5), (3, 43, 3)] {
        nominate(&mut world, &asset, newcomers[i], owner, amount, 1);
    }
    let committee = founders
        .iter()
        .map(|key| ValidatorCommitteeMemberV1 {
            validator: PeerId::new(key.public_key().clone()),
            proof_of_possession: iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap(),
        })
        .collect::<Vec<_>>();
    let generation = ValidatorGenerationV1::from_committee(network(), 0, &committee);
    let incumbent = ValidatorEpochContextV1 {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        version: 1,
        network_id: network(),
        mode: ConsensusMode::Npos,
        authorization: ValidatorEpochAuthorizationV1::genesis(&generation, 10).unwrap(),
        committee,
        leader_seed: [5; 32],
    };
    let ceremony = |keys: &[KeyPair], session_id, attempt_id, start: u64| {
        let peers = keys
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        let size = u16::try_from(keys.len()).unwrap();
        prepared_session_and_signers_fixture_for_keys_v1(
            GlobalThresholdBeaconDkgSessionV1 {
                version: 1,
                network_id: network(),
                session_id,
                attempt_id,
                authority_generation: u64::from(start > 1),
                roster_hash: global_threshold_beacon_roster_hash_v1(&peers),
                committee_size: size,
                threshold: (size - 1) / 3 + 1,
                start_height: start,
                commitments_end_height: start + 1,
                deliveries_end_height: start + 2,
                acceptances_end_height: start + 3,
            },
            keys,
            &budget,
        )
    };
    let (old, signers) = ceremony(&founders, [0x71; 32], [0x71; 32], 1);
    let mut record = RetainedFinalizedGlobalThresholdBeaconSessionV1 {
        session: old.clone(),
        activated_at_height: None,
        retired_at_height: None,
    };
    record.activate(5).unwrap();
    world
        .global_beacon_key_sessions
        .insert(old.record().session_id, record);
    world.global_beacon_active_session.insert(
        GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY,
        old.record().session_id,
    );

    let cut = |world: &mut World, current: &ValidatorEpochContextV1| {
        let height = current.authorization.last_height;
        let hashes = (1..height)
            .map(|h| HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(h.to_le_bytes())))
            .collect::<Vec<_>>();
        let anchor = GlobalThresholdBeaconChainAnchorV1 {
            height: height - 2,
            block_hash: hashes[hashes.len() - 2],
        };
        let mut reducer = GlobalThresholdBeaconPulseAggregatorV1::new(
            old.clone(),
            height - 1,
            anchor,
            component_pulse_context(current),
        )
        .unwrap();
        for signer in &signers[..2] {
            let partial = signer.sign_partial(&old, reducer.payload()).unwrap();
            assert!(reducer.accept_partial(partial).unwrap());
        }
        let pulse = reducer.finalize().unwrap();
        world.global_beacon_latest_pulse.insert(
            GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY,
            validate_persisted_global_threshold_beacon_pulse_v1(&pulse).unwrap(),
        );
        world.global_beacon_pulses.insert(pulse.pulse_id, pulse);
        let params = ChainParamsRecord::from_parameters(world.view().parameters().sumeragi());
        let ready = |height| {
            ScheduledSlot::Ready(ScheduledConfig {
                height,
                epoch: current.clone(),
                params,
            })
        };
        let schedule = ConsensusSchedule::from_owned_entries(vec![
            ready(height - 1),
            ready(height),
            ScheduledSlot::PendingBoundary {
                height: height + 1,
                boundary_height: height,
                predecessor_context_id: current.context_id().unwrap(),
                params,
            },
        ])
        .unwrap();
        let mut cell = world.consensus_schedule.block();
        *cell.get_mut() = RetainedConsensusSchedule::admit(&schedule, &budget).unwrap();
        cell.commit();
        freeze_boundary(&world.view(), &hashes, current, &policy, height, &budget)
            .unwrap()
            .unwrap()
    };
    let first = cut(&mut world, &incumbent);
    let preparing = &first.boundary().next;
    assert_eq!(preparing.committee, incumbent.committee);
    assert_eq!(quorum(preparing.committee.len()), 3);
    let preparation = first.boundary().preparation.clone().unwrap();
    let expected = all
        .iter()
        .filter(|pair| pair.public_key() != newcomers[1].public_key())
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(preparation.committee.len(), 7);
    assert!(
        preparation
            .committee
            .iter()
            .zip(&expected)
            .all(|(seat, k)| seat.validator.public_key() == k.public_key())
    );
    let (next, providers) = ceremony(
        &expected,
        preparation.beacon_session_id().unwrap(),
        preparation.transition_id().unwrap(),
        11,
    );
    world.global_beacon_key_sessions.insert(
        next.record().session_id,
        RetainedFinalizedGlobalThresholdBeaconSessionV1 {
            session: next.clone(),
            activated_at_height: None,
            retired_at_height: None,
        },
    );
    let mut transition = ValidatorCommitteeTransitionV1 {
        preparation,
        credentials: Some(ValidatorCommitteeCredentialsV1 {
            beacon: InstalledBeaconEpochBindingV1 {
                session_id: next.record().session_id,
                transcript_hash: next.record().transcript_hash,
            },
        }),
        readiness: Vec::new(),
        pq_readiness: Vec::new(),
        outcome: None,
    };
    for (i, provider) in providers.iter().enumerate() {
        let validator_index = u32::try_from(i).unwrap();
        let context = transition.readiness_context(validator_index).unwrap();
        let beacon = prove_global_threshold_beacon_seat_readiness_v1(
            provider,
            &next,
            &transition.preparation.generation(),
            &context,
        )
        .unwrap();
        transition
            .readiness
            .push(ValidatorCommitteeSeatReadinessV1 {
                validator_index,
                beacon,
            });
    }
    world.validator_committee_transitions.insert(2, transition);
    let second = cut(&mut world, preparing);
    second.boundary().validate_against(preparing).unwrap();
    let active = &second.boundary().next;
    assert_eq!(
        active.authorization.decision,
        ValidatorEpochDecisionV1::Activate
    );
    assert_eq!(active.authorization.first_height, 21);
    assert_eq!(
        active.committee,
        first.boundary().preparation.as_ref().unwrap().committee
    );
    assert_eq!(quorum(active.committee.len()), 5);
}
