//! Civic steps observe the host transaction's clock and verified pulse history.

use std::num::NonZeroU64;

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    block::BlockHeader,
    governance::economics::sample_mandate,
    parameter::{Parameter, system::SumeragiNposParameters},
};

use super::*;
use crate::{
    governance::parliament::{aligned_sortition_pulse_height_v1, seed_npos_policy_for_tests},
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};

fn state() -> State {
    State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn officer(seed: u8) -> OfficerV1 {
    let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap();
    OfficerV1 {
        account: AccountId::new(key.public_key().clone()),
        group: [seed; 32],
    }
}

fn policy() -> CivicPolicyV1 {
    let mut reviewers = vec![officer(4), officer(5)];
    reviewers.sort_by(|a, b| a.account.cmp(&b.account));
    CivicPolicyV1 {
        escrow: sample_mandate().custody(),
        registrar: officer(1),
        auditor: officer(2),
        agenda: officer(3),
        reviewers,
        review_quorum: 2,
        threshold: 2,
        filing_interval: 3,
        decision_blocks: 30,
        max_deferrals: 1,
        appeal_blocks: 8,
        investigation_cost: 200,
        procedure: [17; 32],
        experiment: None,
    }
}

fn campaign(cutoff: u64, slot: u64) -> ParticipationTermsV1 {
    ParticipationTermsV1 {
        campaign: [1; 32],
        cutoff,
        slot,
        maturity: slot + 20,
        withdrawal_delay: 4,
        registration_floor: 100,
        election_floor: 150,
        tenure: 2,
        required_services: 1,
        backing_terms: [2; 32],
        invitations: 8,
        alternates: 2,
        cohort_floor: 4,
        costs: ServiceCostsV1 {
            time: 100,
            relief: 50,
            access: 10,
            travel: 20,
            translation: 20,
        },
        advance: 100,
        seal_from: slot + 4,
        service_end: slot + 17,
        erase_from: slot + 18,
        panel: PanelRuleV1::Binding,
    }
}

fn application(valid_through: u64) -> CivicActionV1 {
    CivicActionV1::Accredit(AccreditationV1 {
        holder: officer(6),
        subject: [21; 32],
        evidence: [22; 32],
        service_eligible: true,
        completed_services: 1,
        delegate: None,
        valid_through,
    })
}

#[test]
fn accreditation_uses_the_transaction_height_inclusively() {
    let state = state();
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(17).unwrap(),
        None,
        None,
        1_000,
        0,
    ));
    let tx = block.transaction();
    let mut civic = CivicStateV1::new(policy()).unwrap();
    let registrar = civic.policy().registrar.account.clone();
    let before = civic.clone();
    assert_eq!(
        civic.apply(&registrar, &tx, application(16)),
        Err(Error::Expired)
    );
    assert_eq!(civic, before);
    let receipt = civic.apply(&registrar, &tx, application(17)).unwrap();
    assert_eq!(receipt.height, 17);
    assert_eq!(receipt.transfer, None);
    assert_eq!(civic.height, 17);
    assert!(civic.pending.contains_key(&officer(6).account));
}

#[test]
fn pulse_refresh_checks_the_committed_slot_before_the_draw() {
    let state = state();
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(5).unwrap(),
        None,
        None,
        1_000,
        0,
    ));
    let mut tx = block.transaction();
    seed_npos_policy_for_tests(&mut tx, 100);

    for (slot, expected) in [(98, Err(Error::InvalidTerms)), (99, Ok(()))] {
        let mut policy = policy();
        policy.experiment = Some(campaign(50, slot));
        let mut civic = CivicStateV1::new(policy).unwrap();
        let before = civic.clone();
        assert_eq!(civic.sync_pulse(&tx), expected);
        assert_eq!(civic, before);
    }
}

#[test]
fn a_missing_indexed_pulse_refuses_the_entire_step() {
    let parameters = SumeragiNposParameters::default();
    let slot =
        aligned_sortition_pulse_height_v1(3, parameters.epoch_length_blocks().get()).unwrap();
    let state = state();
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(slot).unwrap(),
        None,
        None,
        1_000,
        0,
    ));
    let mut tx = block.transaction();
    tx.world
        .set_parameter_for_testing(Parameter::Custom(parameters.into_custom_parameter()))
        .unwrap();
    let key = (BeaconSessionId::for_network_v1(tx.network_id()), slot);
    tx.world.global_beacon_pulse_slots.insert(key, [9; 32]);
    let mut policy = policy();
    policy.experiment = Some(campaign(2, slot));
    let registrar = policy.registrar.account.clone();
    let mut civic = CivicStateV1::new(policy).unwrap();
    let before = civic.clone();
    assert_eq!(
        civic.apply(&registrar, &tx, application(slot)),
        Err(Error::Evidence)
    );
    assert_eq!(civic, before);

    // With no pulse indexed yet, the same accreditation can proceed.
    assert_eq!(
        tx.world.global_beacon_pulse_slots.remove(key),
        Some([9; 32])
    );
    assert_eq!(
        civic
            .apply(&registrar, &tx, application(slot))
            .unwrap()
            .height,
        slot
    );
}
