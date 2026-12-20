//! Closed native-authority retention uses actual validated material capacities.

use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::sumeragi::epoch::{MAX_VALIDATORS, ValidatorCommitteeMemberV1};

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
fn projected_schedules_check_spare_capacity_in_every_committee() {
    use iroha_data_model::{
        nexus::{ValidatorCommitteePreparationV1, ValidatorElectionPolicyV1},
        sumeragi::epoch::ValidatorEpochBoundaryV1,
    };

    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
    chain.commit(Vec::new());
    let block = chain.committed(2);
    let mut outcome = block.commitment().schedule.clone();
    check_schedule_backing(&outcome).unwrap();
    // Exercise the retention gate on its own, including both optional owners.
    // The gate has no authority to validate a boundary or certify a schedule.
    outcome.boundary = Some(ValidatorEpochBoundaryV1 {
        version: 1,
        height: outcome.height,
        predecessor_context_id: outcome.current.context_id().unwrap(),
        selection_anchor: block.block_hash(),
        next: outcome.current.clone(),
        preparation: Some(ValidatorCommitteePreparationV1 {
            version: 1,
            network_id: outcome.current.network_id,
            selection_epoch: 0,
            selection_height: outcome.height,
            selection_anchor: block.block_hash(),
            target_epoch: 2,
            first_height: 5,
            last_height: 6,
            authority_generation: 1,
            preparing_authorization_id: [1; 32],
            election_seed: [2; 32],
            eligibility: ValidatorElectionPolicyV1::from_npos_parameters(&Default::default())
                .unwrap(),
            committee: outcome.current.committee.clone(),
        }),
    });
    check_schedule_backing(&outcome).unwrap();
    let maximum = committee_backing_bytes().unwrap();
    check_committee_backing(Some(maximum)).unwrap();
    assert!(check_committee_backing(None).is_err());
    assert!(check_committee_backing(Some(maximum + 1)).is_err());
    for position in 0..5 {
        let mut changed = outcome.clone();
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
        assert_eq!(changed, outcome);
        assert!(matches!(
            check_schedule_backing(&changed),
            Err(ExecutionAttemptError::Deferred(_))
        ));
    }
}
