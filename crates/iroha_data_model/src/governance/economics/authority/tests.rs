//! Economic proposal identity, evidence and receipt negatives.

use super::*;
use crate::governance::{
    economics::{sample_mandate, tests::check_copy_frame},
    types::ProposalKind,
};

mod decision_examples;

fn grant() -> EconomicProposalV1 {
    let mandate = sample_mandate();
    let mut recusals: Vec<_> = mandate.roles().into_iter().cloned().collect();
    recusals.sort_unstable();
    EconomicProposalV1 {
        stage: EconomicStageV1::FirstAssembly,
        motion: EconomicMotionV1 {
            proposer: mandate.manager.clone(),
            root: mandate.root,
            facility: mandate.facility,
            action: EconomicActionV1::Grant,
            mandate: norito::encode_canonical(&mandate).unwrap(),
            recusals,
            findings: EconomicFindingsV1 {
                rules: [1; 32],
                agenda: [2; 32],
                interests: [3; 32],
                review: [4; 32],
                coordination: [5; 32],
                coverage_and_loss: [6; 32],
                custody_and_markets: [7; 32],
                conflicts_and_appeals: [8; 32],
            },
            constitution: Some(ConstitutionalTermsV1 {
                disposition: [9; 32],
                funded_alternative: [10; 32],
                challenges: [11; 32],
                electorate_review: [12; 32],
                round: 0,
                interval_ms: 100,
                notice_ms: 20,
            }),
            required_upgrade: None,
        },
    }
}

#[test]
fn economic_mandate_requires_the_successor_parliament_attempt_layout() {
    use crate::isi::{
        framed_instruction_payload,
        governance::CreateParliamentGovernanceAttemptV1,
        layout_successors::{LAYOUTS, Successor},
    };

    let attempt = CreateParliamentGovernanceAttemptV1 {
        proposal: ProposalKind::EconomicMandate(Box::new(grant())),
        attempt_sequence: 0,
    };
    let envelope = attempt.successor_envelope().unwrap();
    let (id, frame) = framed_instruction_payload(&envelope).unwrap();
    let pair = LAYOUTS
        .iter()
        .find(|pair| pair.installed == CreateParliamentGovernanceAttemptV1::WIRE_ID)
        .unwrap();
    assert_eq!(id, pair.successor);
    pair.validate(id, &frame).unwrap();
    assert!(pair.validate(pair.installed, &frame).is_err());
    assert_eq!(
        norito::decode_canonical::<CreateParliamentGovernanceAttemptV1>(&frame).unwrap(),
        attempt
    );
}

#[test]
fn c5_every_stage_changes_the_effect_but_competes_on_the_same_head() {
    let first = grant();
    check_copy_frame(first.motion.findings);
    check_copy_frame(first.motion.constitution.unwrap());
    assert_eq!(first.checked_mandate().unwrap(), sample_mandate());
    assert_eq!(
        first.motion.findings.required(ParliamentBody::PolicyJury),
        None
    );
    let proposal = ProposalKind::EconomicMandate(Box::new(first.clone()));
    assert_eq!(
        proposal.proposal_operator_v1(),
        Some(&first.motion.proposer)
    );
    assert_eq!(
        proposal.first_release_exact_json_u64_invariant_error(),
        None
    );
    assert_eq!(&proposal.encode()[..4], &10_u32.to_le_bytes());
    let bytes = norito::encode_canonical(&proposal).unwrap();
    assert_eq!(
        norito::decode_canonical::<ProposalKind>(&bytes).unwrap(),
        proposal
    );
    let json = norito::json::to_json(&proposal).unwrap();
    assert_eq!(
        norito::json::from_str::<ProposalKind>(&json).unwrap(),
        proposal
    );
    let mut next = first.clone();
    next.stage = EconomicStageV1::SecondAssembly(GovernanceAttemptId::new([22; 32]));
    assert!(!next.stage.final_stage());
    let second = ProposalKind::EconomicMandate(Box::new(next.clone()));
    assert_ne!(proposal.fingerprint(), second.fingerprint());
    assert_eq!(
        proposal.governed_subject_id_v1().unwrap(),
        second.governed_subject_id_v1().unwrap()
    );
    next.stage = EconomicStageV1::CitizenAssent(GovernanceAttemptId::new([23; 32]));
    assert!(next.stage.final_stage());
    let assent = ProposalKind::EconomicMandate(Box::new(next));
    assert_ne!(
        second.effect_preimage_hash_v1(),
        assent.effect_preimage_hash_v1()
    );
    let mut changed = first;
    changed.motion.mandate = norito::encode_canonical(&MandateV1 {
        annex: [99; 32],
        ..sample_mandate()
    })
    .unwrap();
    let amended = ProposalKind::EconomicMandate(Box::new(changed));
    assert_ne!(
        proposal.effect_preimage_hash_v1(),
        amended.effect_preimage_hash_v1()
    );
    assert_eq!(
        proposal.governed_subject_id_v1().unwrap(),
        amended.governed_subject_id_v1().unwrap()
    );
}

#[test]
fn c5_missing_evidence_wrong_stage_duplicate_and_excess_terms_refuse() {
    for fault in 0..12 {
        let mut p = grant();
        let m = &mut p.motion;
        match fault {
            0 => p.stage = EconomicStageV1::Ordinary,
            1 => m.constitution = None,
            2 => m.findings.coverage_and_loss = [0; 32],
            3 => m.findings.coverage_and_loss = m.findings.custody_and_markets,
            4 => m.recusals.swap(0, 1),
            5 => m.mandate.push(0),
            6 => m
                .mandate
                .resize(EconomicProposalV1::MAX_MANDATE_BYTES + 1, 0),
            7 => m.constitution.as_mut().unwrap().interval_ms = u64::MAX,
            8 => m.facility = [81; 32],
            9 => {
                m.recusals.pop();
            }
            10 => m.required_upgrade = Some(ChangeSetId([0; 32])),
            _ => m.action = EconomicActionV1::Resume,
        }
        assert!(p.checked_mandate().is_err(), "fault {fault}");
    }
}

#[test]
fn c5_both_incumbent_and_prospective_managers_are_excluded() {
    let prior = sample_mandate();
    let mut proposal = grant();
    let recipient = AccountId::new(
        iroha_crypto::KeyPair::from_seed(vec![84; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let terms = MandateV1 {
        sequence: 2,
        predecessor: Some(prior.id().unwrap()),
        manager: recipient.clone(),
        ..prior.clone()
    };
    let proposer = &proposal.motion.proposer;
    assert_eq!(
        EconomicProposalV1::required_recusals(proposer, &terms, None),
        Err(RefusalV1::Stale)
    );
    let exclusions = EconomicProposalV1::required_recusals(proposer, &terms, Some(&prior)).unwrap();
    assert_eq!(exclusions.len(), 6);
    assert!(exclusions.contains(&prior.manager) && exclusions.contains(&recipient));
    proposal.motion.proposer = recipient;
    assert!(proposal.checked_mandate().is_err());
}

#[test]
fn c6_receipt_does_not_follow_a_changed_mandate() {
    let mut m = sample_mandate();
    let auth = AuthorizationV1 {
        root: m.root,
        facility: m.facility,
        sequence: m.sequence,
        mandate: m.id().unwrap(),
        predecessor: None,
        action: EconomicActionV1::Grant,
        attempt: GovernanceAttemptId::new([62; 32]),
        certificate: [61; 32],
        activated_at: 10,
    };
    check_copy_frame(auth);
    let wire = norito::encode_canonical(&auth).unwrap();
    assert_eq!(
        norito::decode_canonical::<AuthorizationV1>(&wire).unwrap(),
        auth
    );
    assert_eq!(auth.validate(&m), Ok(()));
    let mut orphan = auth;
    orphan.attempt = GovernanceAttemptId::new([0; 32]);
    assert_eq!(orphan.validate(&m), Err(RefusalV1::Unauthorized));
    m.limits.loss += 1;
    assert_eq!(auth.validate(&m), Err(RefusalV1::Unauthorized));
}

/// A mandate whose five officers are the actors `officers`.
fn officers(officers: [u8; 5]) -> MandateV1 {
    let actor = |i: u8| {
        AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![i; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    };
    let [manager, custodian, auditor, appeal, publisher] = officers.map(actor);
    MandateV1 {
        manager,
        custodian,
        auditor,
        appeal,
        publisher,
        ..sample_mandate()
    }
}

#[test]
fn only_people_with_a_new_office_sign_for_it() {
    let terms = officers([1, 2, 3, 4, 5]);
    let named = |proposer: &AccountId, terms: &MandateV1, held: Option<&MandateV1>| {
        EconomicProposalV1::required_acceptances(proposer, terms, held).unwrap()
    };
    let sorted = |people: &[&AccountId]| {
        let mut people: Vec<_> = people.iter().copied().cloned().collect();
        people.sort_unstable();
        people
    };
    // Nobody held an office. The proposer signs the motion itself.
    assert_eq!(
        named(&terms.manager, &terms, None),
        sorted(&[
            &terms.custodian,
            &terms.auditor,
            &terms.appeal,
            &terms.publisher
        ])
    );
    // An incumbent who keeps the office accepted it before. Otherwise an officer could stop
    // the motion that ends their own power.
    assert!(named(&terms.manager, &terms, Some(&terms)).is_empty());
    // A new person signs, and so does an incumbent who gets another office.
    let changed = officers([1, 3, 2, 4, 6]);
    assert_eq!(
        named(&terms.manager, &changed, Some(&terms)),
        sorted(&[&changed.custodian, &changed.auditor, &changed.publisher])
    );
}

#[test]
fn an_acceptance_covers_one_text_in_one_round_at_every_vote() {
    let first = grant();
    let id = first.motion.digest().unwrap();
    let mut second = first.clone();
    second.stage = EconomicStageV1::SecondAssembly(GovernanceAttemptId::new([22; 32]));
    assert_eq!(second.motion.digest().unwrap(), id);
    let changes: [fn(&mut EconomicMotionV1); 4] = [
        |motion| motion.constitution.as_mut().unwrap().round = 1,
        |motion| motion.findings.rules = [77; 32],
        |motion| motion.mandate.push(0),
        |motion| motion.recusals.truncate(1),
    ];
    let mut seen = std::collections::BTreeSet::from([id]);
    for change in changes {
        let mut motion = first.motion.clone();
        change(&mut motion);
        assert!(seen.insert(motion.digest().unwrap()));
    }
}
