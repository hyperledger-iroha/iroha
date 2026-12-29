//! The campaign clock must agree with the containing transaction's pulse schedule.

use super::*;
use crate::{
    governance::parliament::seed_npos_policy_for_tests,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::{block::BlockHeader, governance::economics::sample_mandate};

#[test]
fn pulse_refresh_checks_the_committed_slot_before_the_draw() {
    let state = State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(
        5_u64.try_into().unwrap(),
        None,
        None,
        1000,
        0,
    ));
    let mut tx = block.transaction();
    seed_npos_policy_for_tests(&mut tx, 100);

    let mandate = sample_mandate();
    let escrow = mandate.custody();
    let officer = |account, tag| OfficerV1 {
        account,
        group: [tag; 32],
    };
    let mut reviewers = vec![officer(mandate.appeal, 4), officer(mandate.publisher, 5)];
    reviewers.sort_by(|a, b| a.account.cmp(&b.account));
    let mut policy = CivicPolicyV1 {
        escrow,
        registrar: officer(mandate.manager, 1),
        auditor: officer(mandate.auditor, 2),
        agenda: officer(mandate.custodian, 3),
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
    };
    for (slot, expected) in [(98, Err(Error::InvalidTerms)), (99, Ok(()))] {
        policy.experiment = Some(ParticipationTermsV1 {
            campaign: [1; 32],
            cutoff: 50,
            slot,
            maturity: 120,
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
            seal_from: 101,
            service_end: 110,
            erase_from: 111,
            panel: PanelRuleV1::Binding,
        });
        let mut civic = CivicStateV1::new(policy.clone()).unwrap();
        let before = civic.clone();
        assert_eq!(civic.sync_pulse(&tx), expected);
        assert_eq!(civic, before);
    }
}
