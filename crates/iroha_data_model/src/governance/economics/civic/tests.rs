//! Wire and policy boundaries for civic access.

use super::*;
use crate::governance::economics::{frame, read_frame, sample_mandate, tests::check_copy_frame};

fn account(i: u8) -> AccountId {
    let key = iroha_crypto::KeyPair::try_from_seed(vec![i; 32], iroha_crypto::Algorithm::Ed25519)
        .unwrap();
    AccountId::new(key.public_key().clone())
}

fn officer(i: u8) -> OfficerV1 {
    OfficerV1 {
        account: account(i),
        group: [i; 32],
    }
}

fn roundtrip<T>(value: &T)
where
    T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a> + Eq + std::fmt::Debug,
{
    let bytes = frame(value).unwrap();
    assert_eq!(&read_frame::<T>(&bytes).unwrap(), value);
}

#[test]
fn commands_are_bounded_nominal_records() {
    let eligibility = AccreditationV1 {
        holder: officer(1),
        subject: [33; 32],
        evidence: [22; 32],
        service_eligible: true,
        completed_services: 5,
        delegate: Some((account(2), [19; 32])),
        valid_through: 900,
    };
    let filing = FilingV1 {
        principal: account(1),
        speaker: account(2),
        borrower: account(3),
        underwriter: account(4),
        custodian: account(5),
        attestor: account(6),
        evidence: [90; 32],
    };
    let publication = PublicationV1 {
        kind: MaterialKindV1::Translation([72; 32]),
        content: [73; 32],
    };
    check_copy_frame(publication);
    let case = super::super::digest(&filing).unwrap();
    let mut reviewed = eligibility.clone();
    reviewed.delegate = Some((account(2), case));
    assert_eq!(filing.case_for(&account(1), &reviewed, 900), Ok(case));
    assert_eq!(filing.case_for(&account(2), &reviewed, 900), Ok(case));
    assert_eq!(
        filing.case_for(&account(1), &reviewed, 901),
        Err(RefusalV1::Expired)
    );
    assert_eq!(
        filing.case_for(&account(2), &eligibility, 899),
        Err(RefusalV1::Unauthorized)
    );
    assert_eq!(
        filing.case_for(&account(3), &reviewed, 898),
        Err(RefusalV1::Unauthorized)
    );
    reviewed.holder.account = account(2);
    assert_eq!(
        filing.case_for(&account(1), &reviewed, 900),
        Err(RefusalV1::Evidence)
    );
    for action in [
        CivicActionV1::Accredit(eligibility.clone()),
        CivicActionV1::Accept(eligibility.clone()),
        CivicActionV1::Confirm(eligibility.clone()),
        CivicActionV1::Petition(PetitionCommandV1 {
            case,
            step: PetitionStepV1::ReviewPublication(Box::new(PublicationReviewV1 {
                author: account(1),
                standing: super::super::digest(&eligibility).unwrap(),
                record: case,
                item: PublicationV1 {
                    kind: MaterialKindV1::Proposal,
                    content: [74; 32],
                },
                evidence: [75; 32],
                valid_through: 903,
            })),
        }),
        CivicActionV1::Subscribe(10_000),
        CivicActionV1::ReturnInvestigationFunds,
        CivicActionV1::Service(ServiceActionV1::Leave(true)),
        CivicActionV1::Petition(PetitionCommandV1 {
            case: [23; 32],
            step: PetitionStepV1::File(Box::new(filing)),
        }),
        CivicActionV1::Petition(PetitionCommandV1 {
            case: [23; 32],
            step: PetitionStepV1::Publish(publication),
        }),
    ] {
        let mut bytes = frame(&action).unwrap();
        assert_eq!(CivicActionV1::from_frame(&bytes), Ok(action));
        bytes.push(0);
        assert!(CivicActionV1::from_frame(&bytes).is_err());
    }
    assert_eq!(
        CivicActionV1::from_frame(&vec![0; MAX_CIVIC_COMMAND_BYTES + 1]),
        Err(RefusalV1::Limit)
    );
    assert!(CivicActionV1::from_frame(&frame(&ServiceActionV1::Seal).unwrap()).is_err());
}

fn participation_policy() -> CivicPolicyV1 {
    let terms = ParticipationTermsV1 {
        campaign: [1; 32],
        cutoff: 2,
        slot: 3,
        maturity: 23,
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
        seal_from: 7,
        service_end: 20,
        erase_from: 21,
        panel: PanelRuleV1::Binding,
    };
    let mut reviewers = vec![officer(14), officer(15)];
    reviewers.sort_by(|a, b| a.account.cmp(&b.account));
    CivicPolicyV1 {
        escrow: account(6),
        registrar: officer(11),
        auditor: officer(12),
        agenda: officer(13),
        reviewers,
        review_quorum: 2,
        threshold: 2,
        filing_interval: 3,
        filing_end: 500,
        decision_blocks: 30,
        max_deferrals: 1,
        appeal_blocks: 8,
        completion_blocks: 32,
        investigation_cost: 200,
        investigation_treasury: officer(9),
        procedure: [17; 32],
        experiment: Some(terms),
    }
}

#[test]
fn mandate_and_successor_keep_personal_substitution_inside_intake() {
    let mut m = sample_mandate();
    let mut policy = participation_policy();
    policy.escrow = m.custody();
    let t = policy.experiment.as_mut().unwrap();
    m.starts = t.cutoff;
    m.review = t.maturity;
    // Servicing and erasure remain possible beyond the mandate's sunset.
    t.service_end = m.expires + 1;
    t.erase_from = t.service_end + 1;
    m.civic_policy = Some(frame(&policy).unwrap());
    let id = m.id().unwrap();

    m.starts += 1;
    assert_eq!(m.validate(), Err(RefusalV1::InvalidTerms));
    m.starts -= 1;
    m.review -= 1;
    assert_eq!(m.validate(), Err(RefusalV1::InvalidTerms));
    m.sequence += 1;
    m.predecessor = Some(id);
    assert_eq!(m.id(), Err(RefusalV1::InvalidTerms));
    m.review += 1;
    assert_ne!(m.id().unwrap(), id);
}

#[test]
fn c1_grant_requires_a_remaining_enrollment_block_but_servicing_can_continue() {
    use crate::governance::{
        economics::{AuthorizationV1, authority::EconomicActionV1},
        types::GovernanceAttemptId,
    };
    let mut policy = participation_policy();
    let mut m = sample_mandate();
    m.starts = policy.experiment.unwrap().cutoff;
    policy.escrow = m.custody();
    m.civic_policy = Some(frame(&policy).unwrap());
    let mut auth = AuthorizationV1 {
        root: m.root,
        facility: m.facility,
        sequence: m.sequence,
        mandate: m.id().unwrap(),
        predecessor: None,
        action: EconomicActionV1::Grant,
        attempt: GovernanceAttemptId::new([62; 32]),
        certificate: [61; 32],
        activated_at: m.starts,
    };
    assert_eq!(auth.validate(&m), Ok(()));
    auth.activated_at += 1;
    assert_eq!(auth.validate(&m), Err(RefusalV1::Expired));
    m.sequence += 1;
    m.predecessor = Some(auth.mandate);
    auth.action = EconomicActionV1::Terminate;
    auth.sequence = m.sequence;
    auth.predecessor = m.predecessor;
    auth.mandate = m.id().unwrap();
    assert_eq!(auth.validate(&m), Ok(()));
}

#[test]
fn term_bounds_disjoint_officers_and_receipts() {
    let mut policy = participation_policy();
    let mut terms = policy.experiment.unwrap();
    assert_eq!(terms.prefunding(), Ok(2000));
    check_copy_frame(terms);
    assert_eq!(policy.validate(), Ok(()));
    roundtrip(&policy);
    policy.agenda.group = policy.auditor.group;
    assert_eq!(policy.validate(), Err(RefusalV1::Conflict));
    terms.slot = terms.cutoff;
    assert_eq!(terms.validate(), Err(RefusalV1::InvalidTerms));
    terms.costs.time = u64::MAX;
    assert_eq!(terms.prefunding(), Err(RefusalV1::Overflow));
    roundtrip(&CivicReceiptV1 {
        height: 4,
        petition: Some(PetitionStatusV1 {
            case: [1; 32],
            received: 4,
            eligibility: [2; 32],
            threshold: 2,
            support: 1,
            phase: PetitionPhaseV1::Collecting,
            decision_by: 34,
            appeal_from: 35,
            appeal_until: 42,
            review_by: 74,
            hearing_by: None,
            deferrals: vec![(5, [9; 32])],
            refusal: None,
            reason: None,
            appeal: None,
            withdrawal: None,
            order: None,
            record: [3; 32],
            unanswered: 0,
        }),
        transfer: Some(CivicTransferV1 {
            from: account(1),
            to: account(2),
            amount: 10,
        }),
    });
    roundtrip(&ParticipationReportV1::default());
}

#[test]
fn i17_completion_windows_always_leave_a_permissionless_close_height() {
    let mut policy = participation_policy();
    policy.completion_blocks = 0;
    assert_eq!(policy.validate(), Err(RefusalV1::InvalidTerms));
    policy.completion_blocks = 32;
    let span = policy.decision_blocks * (1 + u64::from(policy.max_deferrals))
        + policy.appeal_blocks
        + 2 * policy.completion_blocks;
    policy.filing_end = u64::MAX - span;
    assert_eq!(policy.validate(), Err(RefusalV1::Overflow));
    policy.filing_end -= 1;
    assert_eq!(policy.validate(), Ok(()));
    for action in [
        CivicActionV1::ReturnSubscription(account(13)),
        CivicActionV1::ReleasePersonalBond(account(14)),
    ] {
        assert_eq!(
            CivicActionV1::from_frame(&frame(&action).unwrap()),
            Ok(action)
        );
    }
}
