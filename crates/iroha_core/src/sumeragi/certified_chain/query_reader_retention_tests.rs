//! Closed native-authority retention uses actual validated material capacities.

use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::sumeragi::epoch::{MAX_VALIDATORS, ValidatorCommitteeMemberV1};

#[test]
fn query_payload_above_availability_limit_refuses_before_allocation_or_encoding() {
    let maximum = usize::try_from(iroha_sumeragi::availability::MAX_DA_PAYLOAD_SIZE_BYTES).unwrap();
    let pool = iroha_allocation::AllocationBudget::new(0);
    let result = capture_payload_with(maximum + 1, maximum + 1, &pool, 2, |_| {
        panic!("oversize payload reached the writer")
    });
    assert!(matches!(
        result,
        Err(ExecutionAttemptError::Rejected(ChainReadError::Malformed {
            height: 2,
            ..
        }))
    ));
    assert_eq!(pool.reserved_bytes(), 0);
}

fn maximum_epoch() -> ValidatorEpochContextV1 {
    let mut config = TestChainConfig::new(World::new(), 10_000);
    config.validator_keys = Some(
        (0..MAX_VALIDATORS)
            .map(|index| {
                KeyPair::from_seed(
                    vec![u8::try_from(index + 1).unwrap(); 32],
                    Algorithm::BlsNormal,
                )
            })
            .collect(),
    );
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    crate::sumeragi::epoch::authenticated_genesis(prepared.genesis.block())
        .unwrap()
        .into_parts()
        .0
}

#[test]
fn maximum_native_authority_fits_typed_retention_and_exact_boundary_refuses() {
    let epoch = maximum_epoch();
    assert_eq!(epoch.committee.len(), MAX_VALIDATORS);
    let maximum = native_finality_authority_bytes().unwrap();
    let actual = authority_owned_bytes(&epoch).unwrap();
    eprintln!("native authority maximum={maximum}, actual31={actual}");
    assert!(actual <= maximum);
    checked_authority_retention(&epoch, actual).unwrap();
    assert!(matches!(
        checked_authority_retention(&epoch, actual - 1),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    let authority = VerifiedAuthority::new_query(epoch, 1, &mut EpochValidationScope::new())
        .expect("all 31 original BLS keys and proofs pass the ordinary native constructor");
    assert_eq!(authority.committee.members().len(), MAX_VALIDATORS);
    assert!(authority_owned_bytes(&authority.material).unwrap() <= maximum);
}

#[test]
fn validated_authority_cannot_escape_with_unbudgeted_material_capacity() {
    let epoch = maximum_epoch();
    let maximum = native_finality_authority_bytes().unwrap();
    for oversized_committee in [true, false] {
        let mut material = epoch.clone();
        if oversized_committee {
            material
                .committee
                .reserve_exact(maximum / std::mem::size_of::<ValidatorCommitteeMemberV1>() + 1);
        } else {
            material.committee[0]
                .proof_of_possession
                .reserve_exact(maximum);
        }
        assert_eq!(material, epoch, "only actual allocation capacity changed");
        material.validate().unwrap();
        assert!(authority_owned_bytes(&material).unwrap() > maximum);
        assert!(matches!(
            VerifiedAuthority::new_query(material, 1, &mut EpochValidationScope::new()),
            Err(ExecutionAttemptError::Deferred(_))
        ));
    }
}

#[test]
fn narrowed_retention_preserves_bad_pop_and_oversized_roster_rejections() {
    let epoch = maximum_epoch();
    let mut bad_pop = epoch.clone();
    bad_pop.committee[0].proof_of_possession[0] ^= 1;
    bad_pop.committee[0]
        .proof_of_possession
        .reserve_exact(native_finality_authority_bytes().unwrap());
    assert!(matches!(
        VerifiedAuthority::new_query(bad_pop, 1, &mut EpochValidationScope::new()),
        Err(ExecutionAttemptError::Rejected(
            ChainReadError::Committee { .. }
        ))
    ));
    let mut too_many = epoch;
    too_many.committee.push(too_many.committee[0].clone());
    assert_eq!(too_many.committee.len(), MAX_VALIDATORS + 1);
    assert!(matches!(
        VerifiedAuthority::new_query(too_many, 1, &mut EpochValidationScope::new()),
        Err(ExecutionAttemptError::Rejected(
            ChainReadError::Committee { .. }
        ))
    ));
}

#[test]
fn staged_schedule_custody_covers_maximum_committees_and_checks_spare_backing() {
    use crate::sumeragi::schedule::{
        ChainParamsRecord, ConsensusSchedule, ScheduleOutcome, ScheduledConfig,
    };
    use iroha_sumeragi::types::ChainParams;

    let maximum = maximum_committee_bytes().unwrap();
    let epoch = maximum_epoch();
    let params = ChainParamsRecord::from_core(&ChainParams::default());
    let slot = |height| {
        ScheduledSlot::Ready(ScheduledConfig {
            height,
            epoch: epoch.clone(),
            params,
        })
    };
    let first = epoch.authorization.first_height;
    let mut outcome = ScheduleOutcome {
        height: first,
        current: epoch.clone(),
        boundary: None,
        next: slot(first + 1),
        after_next: slot(first + 2),
    };
    let entries = vec![
        slot(first),
        outcome.next.clone(),
        outcome.after_next.clone(),
    ];
    let prefix = ConsensusSchedule::from_owned_entries(entries.clone()).unwrap();
    schedule_custody::check_epoch(&epoch).unwrap();
    schedule_custody::check_outcome(&outcome).unwrap();
    schedule_custody::check_prefix(&prefix).unwrap();
    let schedules = schedule_custody::retained_schedule_bytes().unwrap();
    assert!(schedules >= 17 * maximum + 2 * prefix.retained_slot_bytes());
    assert_eq!(
        native_finality_metadata_bytes().unwrap(),
        schedules + 2 * native_finality_authority_bytes().unwrap()
    );
    let mut extra = Vec::with_capacity(32);
    extra.extend(entries);
    let oversized = ConsensusSchedule::from_owned_entries(extra).unwrap();
    assert_eq!(prefix.entries(), oversized.entries());
    assert!(matches!(
        schedule_custody::check_prefix(&oversized),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    let ScheduledSlot::Ready(last) = &mut outcome.after_next else {
        unreachable!()
    };
    last.epoch.committee[0]
        .proof_of_possession
        .reserve_exact(maximum);
    assert_eq!(outcome.after_next, slot(first + 2));
    assert!(matches!(
        schedule_custody::check_outcome(&outcome),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    let mut genesis = epoch;
    genesis
        .committee
        .reserve_exact(maximum / std::mem::size_of::<ValidatorCommitteeMemberV1>() + 1);
    assert!(matches!(
        schedule_custody::check_epoch(&genesis),
        Err(ExecutionAttemptError::Deferred(_))
    ));
}

#[test]
fn projected_schedules_check_spare_capacity_in_every_committee() {
    use crate::sumeragi::schedule::{ChainParamsRecord, ScheduleOutcome, ScheduledConfig};
    use iroha_data_model::{
        nexus::{ValidatorCommitteePreparationV1, ValidatorElectionPolicyV1},
        parameter::system::{ConsensusMode, SumeragiNposParameters},
        sumeragi::epoch::{
            BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochBoundaryV1,
            ValidatorEpochDecisionV1,
        },
    };
    use iroha_primitives::{
        bigint::BigInt,
        numeric::{MAX_MANTISSA_BYTES, Numeric, Quantity, XOR_QUANTITY_SCALE},
    };
    use iroha_sumeragi::types::ChainParams;

    let mut current = maximum_epoch();
    current.mode = ConsensusMode::Npos;
    current.authorization.last_height = 6;
    let mut next = current.clone();
    next.authorization.epoch += 1;
    next.authorization.first_height = 7;
    next.authorization.last_height = 12;
    next.authorization.previous_authorization_id =
        current.authorization.authorization_id().unwrap();
    next.authorization.decision = ValidatorEpochDecisionV1::Retain;
    next.authorization.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
        session_id: [0x41; 32],
        transcript_hash: [0x42; 32],
    });
    next.leader_seed = [0x43; 32];
    let mut bytes = [0xff; MAX_MANTISSA_BYTES];
    bytes[MAX_MANTISSA_BYTES - 1] = 0x7f;
    let bond = Quantity::try_from_numeric(
        Numeric::try_new(BigInt::from_twos_bytes(&bytes).unwrap(), XOR_QUANTITY_SCALE).unwrap(),
    )
    .unwrap();
    let params = SumeragiNposParameters {
        max_validators: 31,
        epoch_length_blocks: std::num::NonZeroU64::new(6).unwrap(),
        evidence_horizon_blocks: 6,
        slashing_delay_blocks: 6,
        ..Default::default()
    };
    let mut eligibility = ValidatorElectionPolicyV1::from_npos_parameters(&params).unwrap();
    eligibility.min_self_bond = bond.clone();
    eligibility.min_nomination_bond = bond;
    let anchor = iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"boundary custody"));
    let preparation = ValidatorCommitteePreparationV1 {
        version: 1,
        network_id: current.network_id,
        selection_epoch: current.authorization.epoch,
        selection_height: 6,
        selection_anchor: anchor,
        target_epoch: next.authorization.epoch + 1,
        first_height: 13,
        last_height: 18,
        authority_generation: next.authorization.authority_generation + 1,
        preparing_authorization_id: next.authorization.authorization_id().unwrap(),
        election_seed: [0x44; 32],
        eligibility,
        committee: current.committee.clone(),
    };
    let slot = |height| {
        ScheduledSlot::Ready(ScheduledConfig {
            height,
            epoch: next.clone(),
            params: ChainParamsRecord::from_core(&ChainParams::default()),
        })
    };
    let original = ScheduleOutcome {
        height: 6,
        boundary: Some(ValidatorEpochBoundaryV1 {
            version: 1,
            height: 6,
            predecessor_context_id: current.context_id().unwrap(),
            selection_anchor: anchor,
            next: next.clone(),
            preparation: Some(preparation),
        }),
        current,
        next: slot(7),
        after_next: slot(8),
    };
    original.validate().unwrap();
    let wire = norito::encode_canonical(&original).unwrap();
    let decoded: ScheduleOutcome = norito::decode_canonical(&wire).unwrap();
    assert_eq!(decoded, original);
    schedule_custody::check_outcome(&decoded).unwrap();
    let maximum = maximum_committee_bytes().unwrap();
    for position in 0..5 {
        let mut changed = decoded.clone();
        let boundary = changed.boundary.as_mut().unwrap();
        let committee = match position {
            0 => &mut changed.current.committee,
            1 | 2 => {
                let slot = if position == 1 {
                    &mut changed.next
                } else {
                    &mut changed.after_next
                };
                let ScheduledSlot::Ready(config) = slot else {
                    panic!("fixture has ready slots")
                };
                &mut config.epoch.committee
            }
            3 => &mut boundary.next.committee,
            _ => &mut boundary.preparation.as_mut().unwrap().committee,
        };
        if position % 2 == 0 {
            committee
                .reserve_exact(maximum / std::mem::size_of::<ValidatorCommitteeMemberV1>() + 1);
        } else {
            committee[0].proof_of_possession.reserve_exact(maximum);
        }
        assert_eq!(changed, decoded);
        changed.validate().unwrap();
        assert!(matches!(
            schedule_custody::check_outcome(&changed),
            Err(ExecutionAttemptError::Deferred(_))
        ));
    }
}
