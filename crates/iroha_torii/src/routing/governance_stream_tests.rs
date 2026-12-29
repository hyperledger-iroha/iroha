use super::*;
use iroha_data_model::{
    account::AccountId,
    events::data::governance::{
        GovernanceCouncilPersisted, GovernanceEvent, GovernanceLockCreated,
        GovernanceProposalSubmitted,
    },
    isi::governance::CouncilDerivationKind,
};
fn sample_account() -> AccountId {
    let keypair = checked_routing_fixture_keypair(
        0x93,
        iroha_crypto::Algorithm::Ed25519,
        "derive governance stream fixture account key",
    );
    AccountId::new(keypair.public_key().clone())
}
fn find_kind<'a>(payloads: &'a [Value], kind: &str) -> Option<&'a Value> {
    payloads.iter().find(|payload| {
        payload
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|candidate| candidate == kind)
    })
}
#[test]
fn proposal_submitted_emits_proposal_and_referendum_updates() {
    let proposal_id = [0xAB; 32];
    let event = GovernanceEvent::ProposalSubmitted(GovernanceProposalSubmitted {
        id: proposal_id,
        proposer: sample_account(),
        contract_address: Some(
            "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
                .parse()
                .unwrap(),
        ),
    });
    let payloads = governance_stream_payloads(&EventBox::Data(SharedDataEvent::from(
        iroha_data_model::events::data::DataEvent::Governance(event),
    )));
    let proposal = find_kind(&payloads, "ProposalUpdated").unwrap();
    let referendum = find_kind(&payloads, "ReferendumUpdated").unwrap();
    let expected = hex::encode(proposal_id);
    assert_eq!(
        proposal.get("id").and_then(Value::as_str),
        Some(expected.as_str())
    );
    assert_eq!(
        referendum.get("id").and_then(Value::as_str),
        Some(expected.as_str())
    );
}
#[test]
fn lock_created_emits_unlocks_locks_and_tally_updates() {
    let referendum_id = "ref-42".to_owned();
    let event = GovernanceEvent::LockCreated(GovernanceLockCreated {
        referendum_id: referendum_id.clone(),
        owner: sample_account(),
        amount: 100_u64.into(),
        expiry_height: 88,
    });
    let payloads = governance_stream_payloads(&EventBox::Data(SharedDataEvent::from(
        iroha_data_model::events::data::DataEvent::Governance(event),
    )));
    assert!(find_kind(&payloads, "UnlockStatsUpdated").is_some());
    assert_eq!(
        find_kind(&payloads, "LocksUpdated")
            .and_then(|value| value.get("id"))
            .and_then(Value::as_str),
        Some(referendum_id.as_str())
    );
    assert_eq!(
        find_kind(&payloads, "TallyUpdated")
            .and_then(|value| value.get("id"))
            .and_then(Value::as_str),
        Some(referendum_id.as_str())
    );
}
#[test]
fn council_persisted_emits_council_update() {
    let event = GovernanceEvent::CouncilPersisted(GovernanceCouncilPersisted {
        epoch: 7,
        members_count: 5,
        alternates_count: 2,
        candidates_count: 9,
        derived_by: CouncilDerivationKind::Manual,
    });
    let payloads = governance_stream_payloads(&EventBox::Data(SharedDataEvent::from(
        iroha_data_model::events::data::DataEvent::Governance(event),
    )));
    assert!(find_kind(&payloads, "CouncilUpdated").is_some());
}
