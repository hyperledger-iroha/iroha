//! Economic proposal identity, evidence and receipt negatives.

use super::*;
use crate::governance::{economics::sample_mandate, types::ProposalKind};

fn grant() -> EconomicProposalV1 {
    let mandate = sample_mandate();
    let mut recusals: Vec<_> = mandate.roles().into_iter().cloned().collect();
    recusals.sort_unstable();
    EconomicProposalV1 {
        stage: EconomicStageV1::FirstAssembly,
        motion: EconomicMotionV1 {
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
                electorate: [13; 32],
                interval_ms: 100,
                notice_ms: 20,
            }),
            required_upgrade: None,
        },
    }
}

#[test]
fn the_generic_creator_refuses_economic_mandates_on_every_wire() {
    use crate::{
        governance::types::baseline,
        isi::governance::CreateParliamentGovernanceAttemptV1 as Attempt,
    };
    use norito::core::DecodeFromSlice;

    let proposal = ProposalKind::EconomicMandate(Box::new(grant()));
    assert!(baseline::check(&proposal).is_err());
    assert!(baseline::ProposalKind::try_from(&proposal).is_err());
    let attempt = Attempt {
        proposal,
        attempt_sequence: 1,
    };
    assert!(norito::encode_canonical(&attempt).is_err());
    let json = norito::json::to_json(&attempt).unwrap();
    assert!(norito::json::to_json_bounded(&attempt, json.len()).is_err());
    assert!(norito::json::from_str::<Attempt>(&json).is_err());

    // A generic writer can put tag ten in the first field. Both readers
    // must refuse it before it can become a generic governance attempt.
    #[derive(norito::SerializePayload)]
    struct Unchecked {
        proposal: ProposalKind,
        attempt_sequence: u32,
    }
    let raw = Unchecked {
        proposal: attempt.proposal,
        attempt_sequence: 1,
    };
    let (payload, flags) = norito::codec::encode_with_header_flags(&raw);
    let frame = norito::core::frame_bare_with_header_flags::<Attempt>(&payload, flags).unwrap();
    assert!(norito::decode_canonical::<Attempt>(&frame).is_err());
    assert!(norito::codec::decode_adaptive::<Attempt>(&payload).is_err());
    assert!(Attempt::decode_from_slice(&payload).is_err());
}

#[test]
fn c5_every_stage_changes_the_effect_but_competes_on_the_same_head() {
    let first = grant();
    assert_eq!(first.checked_mandate().unwrap(), sample_mandate());
    assert_eq!(
        first.motion.findings.required(ParliamentBody::PolicyJury),
        None
    );
    let proposal = ProposalKind::EconomicMandate(Box::new(first.clone()));
    assert_eq!(proposal.proposal_operator_v1(), None);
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
    let voter = sample_mandate().manager;
    assert_ne!(
        ConstitutionalTermsV1::electorate_digest(&[voter]).unwrap(),
        ConstitutionalTermsV1::electorate_digest(&[]).unwrap()
    );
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
        certificate: [61; 32],
        activated_at: 10,
    };
    let wire = norito::encode_canonical(&auth).unwrap();
    assert_eq!(
        norito::decode_canonical::<AuthorizationV1>(&wire).unwrap(),
        auth
    );
    assert_eq!(auth.validate(&m), Ok(()));
    m.limits.loss += 1;
    assert_eq!(auth.validate(&m), Err(RefusalV1::Unauthorized));
}
