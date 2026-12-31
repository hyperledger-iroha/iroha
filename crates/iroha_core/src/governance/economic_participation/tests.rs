//! C1, C2 and E1. The real anonymous attempt driver exercises C3 separately.

use super::*;
use CivicActionV1 as Act;
use PetitionPhaseV1 as Phase;
use PetitionStepV1 as Step;
use ServiceActionV1 as Service;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::block::BlockHeader;
use norito::{json, json::Value};

mod deadline;
mod maturity;
mod sponsor;

fn civic_example(id: &str) -> Value {
    let examples: Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/governance/parliament_civic_examples_v1.json"
    )))
    .unwrap();
    examples[id].clone()
}

fn account(i: u8) -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![i; 32], Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    )
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed([44; 32]),
    ))
}

fn officer(i: u8) -> OfficerV1 {
    OfficerV1 {
        account: account(i),
        group: [i; 32],
    }
}

fn authorization(i: u8) -> AccreditationV1 {
    AccreditationV1 {
        holder: officer(i),
        subject: [i; 32],
        evidence: [i; 32],
        service_eligible: true,
        completed_services: 2,
        delegate: None,
        valid_through: 1_500,
    }
}

fn rules() -> CivicPolicyV1 {
    let mut reviewers = vec![officer(4), officer(5), officer(6)];
    reviewers.sort_unstable_by(|a, b| a.account.cmp(&b.account));
    CivicPolicyV1 {
        escrow: account(7),
        registrar: officer(1),
        auditor: officer(2),
        agenda: officer(3),
        reviewers,
        review_quorum: 2,
        threshold: 2,
        filing_interval: 3,
        filing_end: 500,
        decision_blocks: 5,
        max_deferrals: 1,
        appeal_blocks: 6,
        completion_blocks: 1_600,
        investigation_cost: 30,
        investigation_treasury: officer(9),
        procedure: [42; 32],
        experiment: Some(ParticipationTermsV1 {
            campaign: [8; 32],
            cutoff: 10,
            slot: 19,
            maturity: 749,
            withdrawal_delay: 2,
            registration_floor: 10_000,
            election_floor: 9_500,
            tenure: 6,
            required_services: 2,
            backing_terms: [9; 32],
            invitations: 4,
            alternates: 2,
            cohort_floor: 2,
            costs: ServiceCostsV1 {
                time: 10,
                relief: 6,
                access: 3,
                travel: 2,
                translation: 1,
            },
            advance: 8,
            seal_from: 21,
            service_end: 31,
            erase_from: 34,
            panel: PanelRuleV1::Binding,
        }),
    }
}

fn accept_review(s: &mut CivicStateV1, height: u64, row: &AccreditationV1) {
    s.apply(&account(1), height, Act::Accredit(row.clone()))
        .unwrap();
    s.apply(&row.holder.account, height, Act::Accept(row.clone()))
        .unwrap();
}

fn accredit(s: &mut CivicStateV1, row: AccreditationV1) {
    accept_review(s, 1, &row);
    s.apply(&account(2), 1, Act::Confirm(row)).unwrap();
}

fn restart(s: &CivicStateV1) -> CivicStateV1 {
    s.validate().unwrap();
    let bytes = norito::to_bytes(s).unwrap();
    let restored: CivicStateV1 = norito::decode_from_bytes(&bytes).unwrap();
    assert_eq!(&restored, s);
    restored.validate().unwrap();
    restored
}

fn refuse(s: &mut CivicStateV1, account: &AccountId, height: u64, action: Act, reason: Error) {
    let before = s.clone();
    assert_eq!(s.apply(account, height, action), Err(reason));
    assert_eq!(*s, before);
}

fn filing() -> FilingV1 {
    FilingV1 {
        principal: account(10),
        speaker: account(11),
        borrower: account(10),
        underwriter: account(12),
        custodian: account(13),
        attestor: account(14),
        evidence: [55; 32],
    }
}

fn petition(case: Id, step: Step) -> Act {
    Act::Petition(PetitionCommandV1 { case, step })
}

fn setup_case(funded: bool, conflict: Option<u8>) -> (CivicStateV1, Id) {
    let mut s = CivicStateV1::new(rules()).unwrap();
    let case = digest(&filing()).unwrap();
    for i in 10..=18 {
        let mut row = authorization(i);
        if i == 10 {
            row.delegate = Some((account(15), case));
        }
        if i == 12
            && let Some(group) = conflict
        {
            row.holder.group = [group; 32];
        }
        accredit(&mut s, row);
    }
    if funded {
        s.apply(&account(9), 2, Act::FundInvestigations(30))
            .unwrap();
    }
    (s, case)
}

#[test]
fn investigation_cash_cannot_escape_the_last_appeal_window() {
    let (mut s, case) = setup_case(true, None);
    let file = petition(case, Step::File(Box::new(filing())));
    let treasury = account(9);
    refuse(
        &mut s,
        &account(10),
        3,
        Act::FundInvestigations(8),
        Error::Unauthorized,
    );
    refuse(
        &mut s,
        &treasury,
        500,
        Act::ReturnInvestigationFunds,
        Error::Pending,
    );
    s.apply(&account(10), 500, file.clone()).unwrap();
    s.apply(&account(16), 500, petition(case, Step::Support))
        .unwrap();
    refuse(&mut s, &account(10), 501, file, Error::Expired);
    refuse(
        &mut s,
        &treasury,
        511,
        Act::ReturnInvestigationFunds,
        Error::Pending,
    );
    let receipt = s
        .apply(&account(10), 512, Act::ReturnInvestigationFunds)
        .unwrap();
    assert_eq!(
        receipt.transfer,
        Some(transfer(&s.policy.escrow, &treasury, 30))
    );
    let mut s = restart(&s);
    assert_eq!(s.escrow_balance(), Ok(0));
    refuse(
        &mut s,
        &treasury,
        513,
        Act::ReturnInvestigationFunds,
        Error::Closed,
    );
    refuse(
        &mut s,
        &treasury,
        513,
        Act::FundInvestigations(1),
        Error::Expired,
    );
}

#[test]
fn i01_i17_late_hearing_reviews_one_missing_document_without_renewing_standing() {
    use MaterialKindV1 as Kind;
    let (mut s, case) = setup_case(true, None);
    let step = |step| petition(case, step);
    s.apply(&account(10), 3, step(Step::File(Box::new(filing()))))
        .unwrap();
    s.apply(&account(16), 4, step(Step::Support)).unwrap();
    let reason = [77; 32];
    s.apply(&account(11), 9, step(Step::Appeal(reason)))
        .unwrap();
    let order = step(Step::OrderHearing(digest(&(case, reason)).unwrap()));
    s.apply(&account(4), 1501, order.clone()).unwrap();
    s.apply(&account(5), 1501, order).unwrap();
    let review = |r| step(Step::ReviewPublication(Box::new(r)));
    let draft = |s: &CivicStateV1, id, kind, n| {
        let author = account(id);
        let standing = digest(&s.accreditation[&author]).unwrap();
        PublicationReviewV1 {
            author,
            standing,
            record: s.petition_status(case).unwrap().record,
            item: PublicationV1 {
                kind,
                content: [n; 32],
            },
            evidence: [91; 32],
            valid_through: 1502,
        }
    };
    for (id, kind, error) in [
        (11, Kind::Question, Error::InvalidTerms),
        (11, Kind::Competing, Error::Conflict),
        (12, Kind::Investigation, Error::Unauthorized),
        (15, Kind::Proposal, Error::Unauthorized),
        (17, Kind::Translation([99; 32]), Error::Evidence),
    ] {
        let r = draft(&s, id, kind, 1);
        refuse(&mut s, &account(1), 1501, review(r), error);
    }
    for (id, kind, n) in [
        (11, Kind::Proposal, 1),
        (17, Kind::Competing, 2),
        (12, Kind::NoAction, 3),
        (11, Kind::Translation([1; 32]), 4),
        (14, Kind::Investigation, 5),
    ] {
        let r = draft(&s, id, kind, n);
        let publish = step(Step::Publish(r.item));
        let request = review(r.clone());
        refuse(
            &mut s,
            &account(3),
            1501,
            request.clone(),
            Error::Unauthorized,
        );
        refuse(&mut s, &account(2), 1501, request.clone(), Error::Pending);
        let mut stale = r.clone();
        stale.standing[0] ^= 1;
        refuse(&mut s, &account(1), 1501, review(stale), Error::Stale);
        s.apply(&account(1), 1501, request.clone()).unwrap();
        refuse(&mut s, &r.author, 1501, publish.clone(), Error::Expired);
        let mut changed = r.clone();
        changed.evidence[0] ^= 1;
        refuse(&mut s, &account(2), 1501, review(changed), Error::Evidence);
        s = restart(&s);
        s.apply(&account(2), 1501, request.clone()).unwrap();
        refuse(&mut s, &account(2), 1501, request.clone(), Error::Duplicate);
        refuse(&mut s, &r.author, 1503, publish.clone(), Error::Expired);
        refuse(&mut s, &account(18), 1501, publish.clone(), Error::Expired);
        let mut other = r.item;
        other.content[0] ^= 1;
        refuse(
            &mut s,
            &r.author,
            1501,
            step(Step::Publish(other)),
            Error::Expired,
        );
        s = restart(&s);
        let receipt = s.apply(&r.author, 1501, publish.clone()).unwrap();
        assert_eq!(receipt.transfer, None);
        assert_eq!(s.accredited(&r.author), Err(Error::Expired));
        refuse(&mut s, &r.author, 1501, publish, Error::Expired);
        refuse(&mut s, &account(1), 1501, request, Error::Stale);
    }
    let record = s.petition_status(case).unwrap().record;
    assert_eq!(s.escrow_balance(), Ok(30));
    s.apply(&account(2), 1502, step(Step::AttestAvailable(record)))
        .unwrap();
    let mut s = restart(&s);
    let paid = s
        .apply(&account(2), 1502, step(Step::Close(record)))
        .unwrap();
    assert_eq!(paid.transfer, Some(transfer(&account(7), &account(14), 30)));
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}

#[test]
fn i01_i06_i08_outsider_can_compel_an_independent_funded_hearing_not_an_award() {
    use MaterialKindV1 as Kind;
    use iroha_data_model::governance::economics::reads::DocketV1;
    let (mut s, case) = setup_case(true, Some(4));
    let public = |state: &CivicStateV1| {
        DocketV1::project(
            state.petition_status(case).unwrap().clone(),
            state.filing(case).unwrap().evidence,
            state
                .publications(case)
                .unwrap()
                .iter()
                .map(|(_, item)| *item)
                .collect(),
            state.petition_attested_root(case),
        )
    };
    let step = |step| petition(case, step);
    let file = step(Step::File(Box::new(filing())));
    refuse(&mut s, &account(16), 3, file.clone(), Error::Unauthorized);
    let receipt = s.apply(&account(15), 3, file.clone()).unwrap();
    assert_eq!(receipt.transfer, None);
    let docket = receipt.petition.unwrap();
    assert_eq!(
        (docket.threshold, docket.decision_by, docket.appeal_from),
        (2, 8, 9)
    );
    refuse(&mut s, &account(15), 3, file, Error::Duplicate);
    let modified = FilingV1 {
        evidence: [56; 32],
        ..filing()
    };
    let second = petition(digest(&modified).unwrap(), Step::File(Box::new(modified)));
    refuse(&mut s, &account(15), 3, second.clone(), Error::Unauthorized);
    refuse(&mut s, &account(10), 3, second, Error::Limit);
    refuse(
        &mut s,
        &account(10),
        3,
        step(Step::Support),
        Error::Duplicate,
    );
    s.apply(&account(16), 4, step(Step::Support)).unwrap();
    assert_eq!(s.filing(case), Some(&filing()));
    refuse(
        &mut s,
        &account(12),
        4,
        step(Step::Refuse([1; 32])),
        Error::Unauthorized,
    );
    s.apply(&account(3), 4, step(Step::Defer([2; 32]))).unwrap();
    refuse(
        &mut s,
        &account(3),
        5,
        step(Step::Defer([3; 32])),
        Error::Limit,
    );
    let appeal = [4; 32];
    refuse(
        &mut s,
        &account(10),
        13,
        step(Step::Appeal(appeal)),
        Error::Pending,
    );
    s.apply(&account(11), 14, step(Step::Appeal(appeal)))
        .unwrap();
    let order = digest(&(case, appeal)).unwrap();
    let remedy = step(Step::OrderHearing(order));
    refuse(&mut s, &account(4), 14, remedy.clone(), Error::Conflict);
    refuse(&mut s, &account(3), 14, remedy.clone(), Error::Unauthorized);
    s.apply(&account(5), 14, remedy.clone()).unwrap();
    refuse(&mut s, &account(5), 14, remedy.clone(), Error::Duplicate);
    assert_eq!(s.petition_status(case).unwrap().phase, Phase::Appealed);
    assert_eq!(s.petition_status(case).unwrap().order, Some(order));
    assert_eq!(public(&s).status.order, None);
    let mut withdrawn = restart(&s);
    withdrawn
        .apply(&account(10), 15, step(Step::Withdraw([7; 32])))
        .unwrap();
    assert_eq!(public(&restart(&withdrawn)).status.order, None);
    let mut s = restart(&s);
    let ordered = s.apply(&account(6), 15, remedy).unwrap();
    assert_eq!(ordered.transfer, None);
    assert_eq!(ordered.petition.unwrap().phase, Phase::Hearing);
    assert_eq!(public(&s).status.order, Some(order));
    assert_eq!(s.unreserved_investigation_cash(), Ok(0));
    assert_eq!(s.escrow_balance(), Ok(30));
    let publish = |kind, i| {
        step(Step::Publish(PublicationV1 {
            kind,
            content: [i; 32],
        }))
    };
    refuse(
        &mut s,
        &account(12),
        16,
        publish(Kind::Competing, 2),
        Error::Conflict,
    );
    refuse(
        &mut s,
        &account(12),
        16,
        publish(Kind::Investigation, 8),
        Error::Unauthorized,
    );
    for (author, kind, i) in [
        (11, Kind::Proposal, 1),
        (17, Kind::Competing, 2),
        (12, Kind::NoAction, 3),
        (10, Kind::Question, 4),
        (11, Kind::Translation([4; 32]), 5),
        (13, Kind::Dissent, 6),
        (14, Kind::Investigation, 8),
    ] {
        s.apply(&account(author), 16, publish(kind, i)).unwrap();
    }
    let old = s.petition_status(case).unwrap().record;
    assert_eq!(public(&s).attested_root, None);
    refuse(
        &mut s,
        &account(2),
        16,
        step(Step::Close(old)),
        Error::Evidence,
    );
    s.apply(&account(2), 16, step(Step::AttestAvailable(old)))
        .unwrap();
    assert_eq!(public(&restart(&s)).attested_root, Some(old));
    s.apply(&account(12), 17, publish(Kind::Response([4; 32]), 7))
        .unwrap();
    assert_eq!(public(&s).attested_root, None);
    s.apply(&account(11), 17, publish(Kind::Question, 9))
        .unwrap();
    let fresh = s.petition_status(case).unwrap().record;
    assert_ne!(old, fresh);
    refuse(
        &mut s,
        &account(2),
        17,
        step(Step::Close(old)),
        Error::Evidence,
    );
    refuse(
        &mut s,
        &account(2),
        17,
        step(Step::Close(fresh)),
        Error::Evidence,
    );
    s.apply(&account(2), 17, step(Step::AttestAvailable(fresh)))
        .unwrap();
    // The auditor has already approved the unchanged report. Timing out
    // cannot redirect the attestor's pay or release it to the treasury.
    let mut delayed = restart(&s);
    let by = delayed.petition_status(case).unwrap().hearing_by.unwrap();
    refuse(
        &mut delayed,
        &account(90),
        by,
        step(Step::Lapse),
        Error::Pending,
    );
    refuse(
        &mut delayed,
        &account(2),
        by + 1,
        step(Step::Close(fresh)),
        Error::Expired,
    );
    let settled = delayed
        .apply(&account(90), by + 1, step(Step::Lapse))
        .unwrap();
    let mut delayed = restart(&delayed);
    assert_eq!(public(&delayed).status.phase, Phase::Closed);
    refuse(
        &mut delayed,
        &account(90),
        by + 2,
        step(Step::Lapse),
        Error::Closed,
    );
    let result = s.apply(&account(2), 17, step(Step::Close(fresh))).unwrap();
    assert_eq!(settled.transfer, result.transfer);
    assert_eq!(settled.petition, result.petition);
    let closed = public(&restart(&s));
    assert_eq!(closed.attested_root, Some(fresh));
    assert_eq!(closed.status.order, Some(order));
    assert_eq!(result.petition.unwrap().unanswered, 1);
    assert_eq!(
        result.transfer,
        Some(transfer(&account(7), &account(14), 30))
    );
    assert_eq!(s.escrow_balance(), Ok(0));
    assert_eq!(s.publications(case).unwrap().len(), 9);
    refuse(
        &mut s,
        &account(2),
        17,
        step(Step::Close(fresh)),
        Error::Closed,
    );
    restart(&s);
}

#[test]
fn optional_publications_cannot_block_a_complete_funded_hearing() {
    use MaterialKindV1 as Kind;

    let (mut s, case) = setup_case(true, None);
    let step = |step| petition(case, step);
    s.apply(&account(10), 3, step(Step::File(Box::new(filing()))))
        .unwrap();
    s.apply(&account(16), 4, step(Step::Support)).unwrap();
    s.apply(&account(3), 5, step(Step::Hear)).unwrap();
    let publish = |kind, id| {
        step(Step::Publish(PublicationV1 {
            kind,
            content: [id; 32],
        }))
    };
    let author = account(18);
    let optional = u8::try_from(MAX_MATERIALS - 5).unwrap();
    for id in 1..=optional {
        s.apply(&author, 6, publish(Kind::Question, id)).unwrap();
    }
    for kind in [Kind::Question, Kind::Dissent, Kind::Response([1; 32])] {
        refuse(&mut s, &author, 6, publish(kind, 99), Error::Capacity);
    }
    s.apply(&account(11), 6, publish(Kind::Proposal, 100))
        .unwrap();
    refuse(
        &mut s,
        &account(11),
        6,
        publish(Kind::Proposal, 101),
        Error::Capacity,
    );
    let mut s = restart(&s);
    for (signer, kind, id) in [
        (17, Kind::Competing, 101),
        (12, Kind::NoAction, 102),
        (14, Kind::Investigation, 103),
    ] {
        s.apply(&account(signer), 7, publish(kind, id)).unwrap();
    }
    refuse(
        &mut s,
        &author,
        7,
        publish(Kind::Translation([200; 32]), 104),
        Error::Evidence,
    );
    let old = s.petition_status(case).unwrap().record;
    refuse(
        &mut s,
        &account(2),
        7,
        step(Step::AttestAvailable(old)),
        Error::Evidence,
    );
    s.apply(&author, 7, publish(Kind::Translation([101; 32]), 104))
        .unwrap();
    assert_eq!(s.publications(case).unwrap().len(), MAX_MATERIALS);
    let record = s.petition_status(case).unwrap().record;
    s.apply(&account(2), 7, step(Step::AttestAvailable(record)))
        .unwrap();
    let receipt = s.apply(&account(2), 8, step(Step::Close(record))).unwrap();
    assert_eq!(
        receipt.transfer,
        Some(transfer(&account(7), &account(14), 30))
    );
    let status = receipt.petition.unwrap();
    assert_eq!(status.phase, Phase::Closed);
    assert_eq!(status.unanswered, u16::from(optional));
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}

#[test]
fn i10_i12_budget_and_conflict_refusals_preserve_a_dated_appeal() {
    for (funded, conflict, expected) in [
        (false, None, Error::Capacity),
        (true, Some(3), Error::Conflict),
        (true, None, Error::Unauthorized),
    ] {
        let (mut s, case) = setup_case(funded, conflict);
        let step = |step| petition(case, step);
        s.apply(&account(10), 3, step(Step::File(Box::new(filing()))))
            .unwrap();
        s.apply(&account(16), 4, step(Step::Support)).unwrap();
        if expected == Error::Unauthorized {
            refuse(
                &mut s,
                &account(3),
                4,
                step(Step::Refuse([0; 32])),
                Error::Evidence,
            );
            s.apply(&account(3), 4, step(Step::Refuse([7; 32])))
                .unwrap();
        }
        let status = s.petition_status(case).unwrap();
        assert_eq!(
            (status.refusal, status.appeal_from, status.appeal_until),
            (Some(expected), 4, 9)
        );
        refuse(
            &mut s,
            &account(10),
            10,
            step(Step::Appeal([1; 32])),
            Error::Expired,
        );
        s.apply(&account(10), 9, step(Step::Appeal([1; 32])))
            .unwrap();
        assert_eq!(s.petition_status(case).unwrap().phase, Phase::Appealed);
        restart(&s);
    }
}

#[test]
fn an_unfunded_appeal_survives_termination_until_lapse_or_voluntary_withdrawal() {
    let (mut s, case) = setup_case(false, None);
    let cmd = |step| petition(case, step);
    assert!(!s.outstanding_obligations());
    s.apply(&account(10), 3, cmd(Step::File(Box::new(filing()))))
        .unwrap();
    s.apply(&account(16), 4, cmd(Step::Support)).unwrap();
    assert_eq!(s.escrow_balance(), Ok(0));
    assert!(s.outstanding_obligations());
    let mut lapsed = restart(&s);
    refuse(
        &mut lapsed,
        &account(16),
        9,
        cmd(Step::Lapse),
        Error::Pending,
    );
    lapsed.apply(&account(16), 10, cmd(Step::Lapse)).unwrap();
    assert!(!restart(&lapsed).outstanding_obligations());
    s.apply(&account(10), 9, cmd(Step::Appeal([9; 32])))
        .unwrap();
    refuse(&mut s, &account(16), 10, cmd(Step::Lapse), Error::Pending);
    let mut abandoned = restart(&s);
    let by = abandoned.petition_status(case).unwrap().review_by;
    assert_eq!(by, 9 + s.policy.completion_blocks);
    let deposit = Act::FundInvestigations(30);
    assert!(s.funds_pending_hearings(&deposit, Some(by)));
    assert!(!s.funds_pending_hearings(&deposit, Some(by + 1)));
    refuse(
        &mut abandoned,
        &account(16),
        by,
        cmd(Step::Lapse),
        Error::Pending,
    );
    refuse(&mut abandoned, &account(9), by + 1, deposit, Error::Expired);
    refuse(
        &mut abandoned,
        &account(5),
        by + 1,
        cmd(Step::OrderHearing([1; 32])),
        Error::Expired,
    );
    let expired = abandoned
        .apply(&account(16), by + 1, cmd(Step::Lapse))
        .unwrap();
    assert_eq!(expired.petition.unwrap().phase, Phase::Lapsed);
    assert!(!restart(&abandoned).outstanding_obligations());
    refuse(
        &mut s,
        &account(11),
        10,
        cmd(Step::Withdraw([6; 32])),
        Error::Unauthorized,
    );
    assert!(s.outstanding_obligations());
    s.apply(&account(10), 10, cmd(Step::Withdraw([6; 32])))
        .unwrap();
    assert!(!restart(&s).outstanding_obligations());
    assert_eq!(s.petition_status(case).unwrap().withdrawal, Some([6; 32]));
    refuse(
        &mut s,
        &account(10),
        11,
        cmd(Step::Withdraw([7; 32])),
        Error::Closed,
    );
}

#[test]
fn corrections_need_the_independent_review_of_the_exact_subject() {
    let mut s = CivicStateV1::new(rules()).unwrap();
    let row = authorization(10);
    s.apply(&account(1), 1, Act::Accredit(row.clone())).unwrap();
    assert!(!s.retained_accounts().contains(&account(10)));
    refuse(
        &mut s,
        &account(2),
        1,
        Act::Confirm(row.clone()),
        Error::Pending,
    );
    refuse(
        &mut s,
        &account(11),
        1,
        Act::Accept(row.clone()),
        Error::Unauthorized,
    );
    s.apply(&account(10), 1, Act::Accept(row.clone())).unwrap();
    assert!(!s.retained_accounts().contains(&account(10)));
    refuse(
        &mut s,
        &account(10),
        1,
        Act::Accept(row.clone()),
        Error::Duplicate,
    );
    refuse(
        &mut s,
        &account(1),
        1,
        Act::Confirm(row.clone()),
        Error::Unauthorized,
    );
    let mut altered = row.clone();
    altered.completed_services = 9;
    refuse(
        &mut s,
        &account(2),
        1,
        Act::Confirm(altered.clone()),
        Error::Evidence,
    );
    s.apply(&account(2), 1, Act::Confirm(row)).unwrap();
    altered.evidence = [21; 32];
    accredit(&mut s, altered.clone());
    let mut duplicate = authorization(11);
    duplicate.subject = altered.subject;
    s.apply(&account(1), 1, Act::Accredit(duplicate.clone()))
        .unwrap();
    s.apply(&account(11), 1, Act::Accept(duplicate.clone()))
        .unwrap();
    refuse(
        &mut s,
        &account(2),
        1,
        Act::Confirm(duplicate),
        Error::Duplicate,
    );
    s.apply(&account(11), 1, Act::CancelReview(account(11)))
        .unwrap();
    assert_eq!(s.accreditation.get(&account(10)), Some(&altered));
    restart(&s);
}

#[test]
fn reverse_references_survive_restart_and_end_with_their_obligations() {
    let (mut s, case) = setup_case(true, None);
    let pending = authorization(80);
    s.apply(&account(1), 3, Act::Accredit(pending.clone()))
        .unwrap();
    assert!(!s.retained_accounts().contains(&account(80)));
    s.apply(&account(80), 3, Act::Accept(pending)).unwrap();
    assert!(!s.retained_accounts().contains(&account(80)));
    s.apply(&account(80), 3, Act::CancelReview(account(80)))
        .unwrap();
    assert!(!s.retained_accounts().contains(&account(80)));
    s.apply(
        &account(10),
        3,
        petition(case, Step::File(Box::new(filing()))),
    )
    .unwrap();
    s.apply(&account(16), 4, petition(case, Step::Support))
        .unwrap();
    s.apply(&account(3), 4, petition(case, Step::Hear)).unwrap();
    assert_eq!(s.retained_accounts(), BTreeSet::from([account(10)]));
    s.apply(
        &account(14),
        4,
        petition(
            case,
            Step::Publish(PublicationV1 {
                kind: MaterialKindV1::Investigation,
                content: [63; 32],
            }),
        ),
    )
    .unwrap();
    s.apply(&account(17), 5, Act::Subscribe(100)).unwrap();
    s.apply(&account(18), 6, Act::Service(Service::Fund))
        .unwrap();
    s.apply(&account(11), 6, Act::Service(Service::Enroll))
        .unwrap();
    s.refresh_holds(1_501, |_| false);
    s.apply(&account(17), 1_501, Act::ReturnSubscription(account(17)))
        .unwrap();
    let mut s = restart(&s);
    assert_eq!(
        s.retained_accounts(),
        [10, 14, 18].map(account).into_iter().collect()
    );
    s.apply(&account(18), 1_502, Act::Service(Service::Refund))
        .unwrap();
    assert!(s.outstanding_obligations());
    assert_eq!(
        s.retained_accounts(),
        [10, 14].map(account).into_iter().collect()
    );
    assert_eq!(
        s.apply(&account(13), 1_503, Act::Service(Service::Purge)),
        Err(Error::Duplicate)
    );
}

#[test]
fn i12_service_draws_shift_bank_representation_when_only_available_citizens_enroll() {
    // Fix the sample and tolerance before the draws. A quarter seat is more
    // than six standard errors for either five-seat sample without replacement.
    const DRAWS: u64 = 512;
    const TOLERANCE: u64 = DRAWS / 4;
    let cases: Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/governance/parliament_economics_v1.json"
    )))
    .unwrap();
    let given = &cases["I12"]["given"];
    let expected = &cases["I12"]["expect"];
    let count = |key: &str| usize::try_from(given[key].as_u64().unwrap()).unwrap();
    let bank = count("bank_available");
    let available = bank + count("others_available");
    let seats = count("seats");
    assert_eq!(
        (count("citizens"), bank, available, seats),
        (100, 20, 25, 5)
    );

    let mut policy = rules();
    let terms = policy.experiment.as_mut().unwrap();
    terms.invitations = u16::try_from(seats).unwrap();
    terms.alternates = 0;
    let slot = terms.slot;
    let mut full = CivicStateV1::new(policy).unwrap();
    let funder = account(10);
    accredit(&mut full, authorization(10));
    let citizens: Vec<_> = (0..count("citizens"))
        .map(|i| {
            let id = u8::try_from(20 + i).unwrap();
            accredit(&mut full, authorization(id));
            account(id)
        })
        .collect();
    full.apply(&funder, 2, Act::Service(Service::Fund)).unwrap();
    for member in &citizens[..available] {
        full.apply(member, 3, Act::Service(Service::Enroll))
            .unwrap();
    }
    let restricted = full.clone();
    for member in &citizens[available..] {
        full.apply(member, 3, Act::Service(Service::Enroll))
            .unwrap();
    }

    let employees: BTreeSet<_> = citizens[..bank].iter().collect();
    for (roster, target) in [
        (full, "expected_bank_full"),
        (restricted, "expected_bank_available"),
    ] {
        let mut total = 0u64;
        let mut counts = BTreeSet::new();
        for index in 0..DRAWS {
            // Pair both populations on the same deterministic pulse outputs.
            let mut sample = roster.clone();
            let seed = digest(&([12_u8; 32], index)).unwrap();
            sample.draw(&network(), slot, seed, slot).unwrap();
            sample.apply(&funder, slot, Act::RecordDraw).unwrap();
            let invited: BTreeSet<_> = citizens
                .iter()
                .filter(|id| sample.service_invitation(id).is_some())
                .collect();
            assert_eq!(invited.len(), seats);
            assert!(
                invited
                    .iter()
                    .all(|id| roster.trial.enrolled.contains_key(*id))
            );
            let bank_seats = invited.intersection(&employees).count();
            total += u64::try_from(bank_seats).unwrap();
            counts.insert(bank_seats);
        }
        assert!(counts.len() > 1, "invariant draw count for {target}");
        let mean = expected[target].as_u64().unwrap();
        assert!(
            total.abs_diff(DRAWS * mean) <= TOLERANCE,
            "{target}: {total} bank seats across {DRAWS} draws"
        );
    }
}

#[test]
fn c1_i12_subscription_has_no_nomination_power_and_substitution_preserves_tenure() {
    let example = civic_example("C1");
    let g = &example["given"];
    let count = u8::try_from(g["applicants"].as_u64().unwrap()).unwrap();
    let mut policy = rules();
    let t = policy.experiment.as_mut().unwrap();
    t.registration_floor = g["registration_floor"].as_u64().unwrap();
    t.tenure = g["tenure"].as_u64().unwrap();
    t.slot = g["slot"].as_u64().unwrap();
    t.maturity = t.slot + g["pooled_blocks"].as_u64().unwrap();
    t.withdrawal_delay = g["withdrawal_delay"].as_u64().unwrap();
    let mut s = CivicStateV1::new(policy).unwrap();
    accredit(&mut s, authorization(10));
    let applicants = (20..20 + count)
        .map(|i| {
            accredit(&mut s, authorization(i));
            account(i)
        })
        .collect::<Vec<_>>();
    let sponsor = account(10);
    let pool = g["pool"].as_u64().unwrap();
    let funding = s.apply(&sponsor, 2, Act::Subscribe(pool)).unwrap();
    assert_eq!(
        funding.transfer,
        Some(transfer(&sponsor, &account(7), 100_000))
    );
    refuse(&mut s, &sponsor, 2, Act::ApplyForBacking, Error::Conflict);
    refuse(
        &mut s,
        &sponsor,
        2,
        Act::Subscribe(10_000),
        Error::Duplicate,
    );
    for applicant in &applicants {
        s.apply(applicant, 3, Act::ApplyForBacking).unwrap();
    }
    refuse(
        &mut s,
        &sponsor,
        11,
        Act::ReturnSubscription(sponsor.clone()),
        Error::Pending,
    );
    refuse(&mut s, &sponsor, 12, Act::Subscribe(10_000), Error::Closed);
    assert_eq!(s.draw(&network(), 20, [4; 32], 20), Err(Error::Stale));
    let mut restarted = restart(&s);
    let observed = CivicObservationV1 {
        pulse: Some((19, [4; 32])),
        holds: None,
    };
    let observed = norito::decode_from_bytes(&norito::to_bytes(&observed).unwrap()).unwrap();
    assert_eq!(
        restarted.replay_verified(&network(), 18, &observed),
        Err(Error::Evidence)
    );
    restarted
        .replay_verified(&network(), 19, &observed)
        .unwrap();
    s.draw(&network(), 19, [4; 32], 19).unwrap();
    for candidate in [&mut s, &mut restarted] {
        candidate.apply(&sponsor, 19, Act::RecordDraw).unwrap();
        assert_eq!(
            candidate.draw(&network(), 19, [5; 32], 19),
            Err(Error::Duplicate)
        );
        refuse(candidate, &sponsor, 19, Act::RecordDraw, Error::Duplicate);
    }
    assert_eq!(s, restarted);
    let winners = applicants
        .iter()
        .filter(|who| s.backed(who))
        .collect::<Vec<_>>();
    assert_eq!(winners.len(), 10);
    let retained = winners[0];
    let eligible_from = (19..=25)
        .find(|&h| s.eligible_for_service(retained, h))
        .unwrap();
    assert!(!s.eligible_for_service(retained, 24));
    assert!(s.eligible_for_service(retained, 25));
    assert!(s.eligible_for_service(retained, 748));
    assert!(!s.eligible_for_service(retained, 749));
    refuse(
        &mut s,
        retained,
        748,
        Act::SubstitutePersonalBond,
        Error::Pending,
    );
    let mut replay = restart(&s);
    s.refresh_holds(749, |who| who == retained);
    let mut observed = CivicObservationV1 {
        pulse: None,
        holds: Some(s.hold_mask().unwrap()),
    };
    observed.holds.as_mut().unwrap()[7] = u64::MAX;
    assert_eq!(
        replay.replay_verified(&network(), 749, &observed),
        Err(Error::Evidence)
    );
    observed.holds = Some(s.hold_mask().unwrap());
    replay.replay_verified(&network(), 749, &observed).unwrap();
    assert_eq!(s, replay);
    refuse(
        &mut s,
        &sponsor,
        749,
        Act::ReturnSubscription(sponsor.clone()),
        Error::Pending,
    );
    refuse(
        &mut s,
        &sponsor,
        749,
        Act::SubstitutePersonalBond,
        Error::Unauthorized,
    );
    let bond = s.apply(retained, 749, Act::SubstitutePersonalBond).unwrap();
    assert_eq!(bond.transfer, Some(transfer(retained, &account(7), 10_000)));
    assert!(s.eligible_for_service(retained, 749));
    assert!(!s.eligible_for_service(winners[1], 749));
    let personal = s.proposed_registration(retained, 749).unwrap();
    assert!(personal.personal);
    let eligible_at_maturity = applicants
        .iter()
        .filter(|who| s.eligible_for_service(who, 749))
        .count();
    refuse(
        &mut s,
        retained,
        749,
        Act::SubstitutePersonalBond,
        Error::Duplicate,
    );
    let release = s
        .apply(&sponsor, 749, Act::ReturnSubscription(sponsor.clone()))
        .unwrap();
    assert_eq!(
        release.transfer,
        Some(transfer(&account(7), &sponsor, 100_000))
    );
    assert_eq!(s.escrow_balance(), Ok(10_000));
    refuse(
        &mut s,
        &sponsor,
        749,
        Act::ReturnSubscription(sponsor.clone()),
        Error::Unauthorized,
    );
    let mut s = restart(&s);
    s.refresh_holds(751, |member| member == retained);
    refuse(
        &mut s,
        retained,
        751,
        Act::ReleasePersonalBond(retained.clone()),
        Error::Pending,
    );
    let held = s.escrow_balance().unwrap();
    s.refresh_holds(752, |_| false);
    s.apply(retained, 752, Act::ReleasePersonalBond(retained.clone()))
        .unwrap();
    assert!(!s.eligible_for_service(retained, 752));
    assert_eq!(s.escrow_balance(), Ok(0));
    assert_eq!(
        json!({
            "pooled": (winners.len()),
            "eligible_from": eligible_from,
            "personal_since": (personal.since),
            "withdraw_from": (personal.withdraw_from),
            "eligible_at_maturity": eligible_at_maturity,
            "sponsor_refund": (release.transfer.unwrap().amount),
            "held_principal": held,
            "final_escrow": (s.escrow_balance().unwrap()),
        }),
        example["expect"]
    );
    restart(&s);
}

#[test]
fn late_pulse_observation_never_invents_service_invitations_on_replay() {
    let mut initial = CivicStateV1::new(rules()).unwrap();
    let sponsor = account(10);
    accredit(&mut initial, authorization(10));
    let volunteers: Vec<_> = (20..24)
        .map(|i| {
            accredit(&mut initial, authorization(i));
            account(i)
        })
        .collect();
    let terms = initial.policy.experiment.unwrap();
    initial
        .apply(&sponsor, 2, Act::Service(Service::Fund))
        .unwrap();
    initial
        .apply(&sponsor, 2, Act::Subscribe(terms.registration_floor))
        .unwrap();
    for member in &volunteers {
        initial
            .apply(member, 3, Act::Service(Service::Enroll))
            .unwrap();
    }
    initial
        .apply(&volunteers[0], 3, Act::ApplyForBacking)
        .unwrap();
    let seed = [9; 32];
    let observation = CivicObservationV1 {
        pulse: Some((terms.slot, seed)),
        holds: None,
    };
    for height in [terms.service_end, terms.service_end + 1, terms.erase_from] {
        let mut live = initial.clone();
        let mut replay = restart(&initial);
        live.draw(&network(), terms.slot, seed, height).unwrap();
        replay
            .replay_verified(&network(), height, &observation)
            .unwrap();
        for state in [&mut live, &mut replay] {
            state.apply(&sponsor, height, Act::RecordDraw).unwrap();
            assert!(state.backed(&volunteers[0]));
            for member in &volunteers {
                assert_eq!(
                    state.service_invitation(member).is_some(),
                    height == terms.service_end
                );
            }
            let refund = state
                .apply(
                    &sponsor,
                    height.max(terms.service_end + 1),
                    Act::Service(Service::Refund),
                )
                .unwrap();
            assert_eq!(refund.transfer.unwrap().amount, terms.prefunding().unwrap());
            let report = restart(state).participation_report_at(state.height);
            if height == terms.service_end {
                let report = report.unwrap();
                assert_eq!((report.prepaid.invited, report.ordinary.invited), (2, 2));
            } else {
                assert_eq!(report, Err(Error::Capacity));
            }
        }
        assert_eq!(live, replay);
    }
}

#[test]
fn c2_last_boat_replacement_never_changes_the_original_denominator() {
    let example = civic_example("C2");
    let g = &example["given"];
    let count = |key: &str| u16::try_from(g[key].as_u64().unwrap()).unwrap();
    let cost = |key: &str| g["costs"][key].as_u64().unwrap();
    let mut base = rules();
    let t = base.experiment.as_mut().unwrap();
    t.invitations = count("invitations");
    t.alternates = count("alternates");
    t.cohort_floor = count("cohort_floor");
    t.advance = g["advance"].as_u64().unwrap();
    t.costs = ServiceCostsV1 {
        time: cost("time"),
        relief: cost("relief"),
        access: cost("access"),
        travel: cost("travel"),
        translation: cost("translation"),
    };
    let mut actual = Vec::new();
    for trial in g["trials"].as_array().unwrap() {
        let leave_early = trial["leave_before_seal"].as_bool().unwrap();
        let advisory = trial["advisory"].as_bool().unwrap();
        let mut policy = base.clone();
        policy.experiment.as_mut().unwrap().panel = if advisory {
            PanelRuleV1::AdvisoryWithReplacement
        } else {
            PanelRuleV1::Binding
        };
        let mut s = CivicStateV1::new(policy).unwrap();
        let volunteers = (20..28)
            .map(|i| {
                accredit(&mut s, authorization(i));
                account(i)
            })
            .collect::<Vec<_>>();
        let funder = account(10);
        accredit(&mut s, authorization(10));
        let tx = Act::Service;
        let expense = s.apply(&funder, 2, tx(Service::Fund)).unwrap();
        assert_eq!(expense.transfer.unwrap().amount, 132);
        refuse(&mut s, &funder, 2, tx(Service::Enroll), Error::Conflict);
        for member in &volunteers {
            s.apply(member, 3, tx(Service::Enroll)).unwrap();
        }
        s.draw(&network(), 19, [9; 32], 19).unwrap();
        let mut original = Vec::new();
        for person in &volunteers {
            if let Some((prepaid, false)) = s.service_invitation(person) {
                if prepaid {
                    refuse(&mut s, person, 19, tx(Service::Available), Error::Pending);
                    let paid = s.apply(person, 19, tx(Service::ReceiveAdvance)).unwrap();
                    assert_eq!(paid.transfer.unwrap().amount, 8);
                }
                original.push(person.clone());
            }
        }
        assert_eq!(original.len(), 4);
        for person in &original {
            s.apply(person, 20, tx(Service::Available)).unwrap();
        }
        // Compare the same treatment in each run, independent of account order.
        let leaving = original
            .iter()
            .find(|who| s.service_invitation(who) == Some((true, false)))
            .unwrap();
        if leave_early {
            s.apply(leaving, 20, tx(Service::Leave(true))).unwrap();
            let standby = volunteers
                .iter()
                .find(|m| s.service_invitation(m) == Some((false, true)))
                .unwrap();
            s.apply(standby, 20, tx(Service::Available)).unwrap();
        }
        refuse(&mut s, &funder, 20, tx(Service::Seal), Error::Pending);
        let mut s = restart(&s);
        assert_eq!(s.participation_report_at(20), Err(Error::Pending));
        s.apply(&funder, 21, tx(Service::Seal)).unwrap();
        refuse(&mut s, &funder, 21, tx(Service::Seal), Error::Duplicate);
        for person in &original {
            if leave_early && person == leaving {
                continue;
            }
            refuse(
                &mut s,
                person,
                22,
                tx(Service::Attend(person.clone())),
                Error::Unauthorized,
            );
            s.apply(&account(2), 22, tx(Service::Attend(person.clone())))
                .unwrap();
            if person == leaving {
                s.apply(person, 22, tx(Service::Leave(true))).unwrap();
            } else {
                s.apply(&account(2), 22, tx(Service::Complete(person.clone())))
                    .unwrap();
            }
            s.apply(person, 22, tx(Service::Reimburse)).unwrap();
            refuse(&mut s, person, 22, tx(Service::Reimburse), Error::Closed);
        }
        // Pay a real replacement while keeping the original denominator.
        // In the advisory experiment that replacement can also leave.
        let mut alternate_cost = 0;
        let mut prior = None;
        for _ in 0..(usize::from(leave_early) + usize::from(advisory)) {
            let member = volunteers
                .iter()
                .find(|id| s.service_invitation(id) == Some((false, true)) && prior != Some(*id))
                .unwrap();
            prior = Some(member);
            if !leave_early || alternate_cost > 0 {
                s.apply(member, 22, tx(Service::Available)).unwrap();
            }
            s.apply(&account(2), 22, tx(Service::Attend(member.clone())))
                .unwrap();
            let cost = s.apply(member, 22, tx(Service::Reimburse)).unwrap();
            alternate_cost += cost.transfer.unwrap().amount;
            if leave_early && advisory && alternate_cost == 22 {
                s.apply(member, 22, tx(Service::Leave(false))).unwrap();
            } else {
                s.apply(&account(2), 22, tx(Service::Complete(member.clone())))
                    .unwrap();
            }
        }
        let substitutes = volunteers
            .iter()
            .filter(|id| s.service_invitation(id) == Some((false, true)))
            .count();
        assert_eq!(
            substitutes,
            usize::from(leave_early) + usize::from(advisory)
        );
        // No civic action is needed between the last attendance at 22 and
        // the first publishable observation at 32. Claims remain open at 31.
        let quiet = restart(&s);
        assert_eq!(quiet.participation_report_at(21), Err(Error::Stale));
        assert_eq!(quiet.participation_report_at(31), Err(Error::Pending));
        let published = quiet.participation_report_at(32).unwrap();
        assert_eq!(quiet, s);
        let balance = s.escrow_balance().unwrap();
        let refund = s.apply(&funder, 32, tx(Service::Refund)).unwrap();
        assert_eq!(
            refund.transfer,
            Some(transfer(&account(7), &funder, balance))
        );
        let totals = s.participation_report_at(32).unwrap();
        assert_eq!(published, totals);
        assert_eq!((totals.prepaid.invited, totals.ordinary.invited), (2, 2));
        assert_eq!(totals.prepaid.completed + totals.ordinary.completed, 3);
        assert_eq!(totals.prepaid.unanswered + totals.ordinary.unanswered, 1);
        assert_eq!(
            totals.prepaid.paid + totals.ordinary.paid + balance + alternate_cost,
            132
        );
        assert_eq!(
            totals.alternates,
            (substitutes >= 2).then_some(CohortV1 {
                invited: 2,
                available: 2,
                attended: 2,
                departed: 1,
                completed: 1,
                paid: 44,
                ..Default::default()
            })
        );
        assert_eq!(totals.before_seal, u16::from(leave_early));
        assert_eq!(totals.after_seal, u16::from(advisory));
        actual.push(json!({
            "invited": (totals.prepaid.invited + totals.ordinary.invited),
            "completed": (totals.prepaid.completed + totals.ordinary.completed),
            "unanswered": (totals.prepaid.unanswered + totals.ordinary.unanswered),
            "before_seal": (totals.before_seal),
            "after_seal": (totals.after_seal),
            "prepaid_cost": (totals.prepaid.paid),
            "ordinary_cost": (totals.ordinary.paid),
            "published_alternate_cost": (totals.alternates.map(|group| group.paid)),
            "refund": (refund.transfer.unwrap().amount),
        }));
        assert_eq!(s.escrow_balance(), Ok(0));
        refuse(&mut s, &funder, 33, tx(Service::Purge), Error::Pending);
        s.apply(&funder, 34, tx(Service::Purge)).unwrap();
        assert!(
            original
                .iter()
                .all(|person| s.service_invitation(person).is_none())
        );
        assert_eq!(restart(&s).participation_report_at(34), Ok(totals));
    }
    assert_eq!(Value::Array(actual), example["expect"]);
}

#[test]
fn c2_alternate_publication_counts_actual_invitations_and_survives_purge() {
    let mut policy = rules();
    let terms = policy.experiment.as_mut().unwrap();
    terms.invitations = 6;
    terms.alternates = 4;
    terms.cohort_floor = 3;
    let mut s = CivicStateV1::new(policy).unwrap();
    let funder = account(10);
    accredit(&mut s, authorization(10));
    let volunteers: Vec<_> = (20..30)
        .map(|id| {
            accredit(&mut s, authorization(id));
            account(id)
        })
        .collect();
    let tx = Act::Service;
    s.apply(&funder, 2, tx(Service::Fund)).unwrap();
    for member in &volunteers {
        s.apply(member, 3, tx(Service::Enroll)).unwrap();
    }
    s.draw(&network(), 19, [9; 32], 19).unwrap();
    let ordinary = volunteers
        .iter()
        .find(|id| s.service_invitation(id) == Some((false, false)))
        .unwrap();
    s.apply(ordinary, 19, tx(Service::Decline)).unwrap();
    let first = volunteers
        .iter()
        .find(|id| s.service_invitation(id) == Some((false, true)))
        .unwrap();
    s.apply(first, 19, tx(Service::Decline)).unwrap();
    let hidden = s.participation_report_at(32).unwrap();
    assert_eq!((hidden.before_seal, hidden.alternates), (2, None));
    let mut quiet = s.clone();
    quiet.apply(&funder, 34, tx(Service::Purge)).unwrap();
    assert_eq!(restart(&quiet).participation_report_at(34), Ok(hidden));

    // The second alternate leaves a question open. The third never responds.
    // The fourth remains on standby and never enters a published denominator.
    let second = volunteers
        .iter()
        .find(|id| *id != first && s.service_invitation(id) == Some((false, true)))
        .unwrap();
    s.apply(second, 20, tx(Service::Available)).unwrap();
    s.apply(second, 20, tx(Service::Leave(true))).unwrap();
    let visible = s.participation_report_at(32).unwrap();
    assert_eq!(visible.prepaid, hidden.prepaid);
    assert_eq!(visible.ordinary, hidden.ordinary);
    assert_eq!(
        visible.alternates,
        Some(CohortV1 {
            invited: 3,
            available: 1,
            declined: 1,
            departed: 1,
            unanswered: 1,
            ..Default::default()
        })
    );
    s.apply(&funder, 34, tx(Service::Purge)).unwrap();
    assert!(
        volunteers
            .iter()
            .all(|id| s.service_invitation(id).is_none())
    );
    assert_eq!(restart(&s).participation_report_at(34), Ok(visible));
}

#[test]
fn c2_postponing_seal_preserves_the_draw_and_original_expense_deadline() {
    let mut s = CivicStateV1::new(rules()).unwrap();
    let funder = account(10);
    accredit(&mut s, authorization(10));
    let volunteers: Vec<_> = (20..28)
        .map(|i| {
            accredit(&mut s, authorization(i));
            account(i)
        })
        .collect();
    let tx = Act::Service;
    s.apply(&funder, 2, tx(Service::Fund)).unwrap();
    for who in &volunteers {
        s.apply(who, 3, tx(Service::Enroll)).unwrap();
    }
    s.draw(&network(), 19, [9; 32], 19).unwrap();
    let declined = volunteers
        .iter()
        .find(|who| s.service_invitation(who) == Some((true, false)))
        .unwrap();
    let silent = volunteers
        .iter()
        .find(|who| s.service_invitation(who) == Some((false, false)))
        .unwrap();
    for who in &volunteers {
        if s.service_invitation(who) == Some((true, false)) {
            s.apply(who, 19, tx(Service::ReceiveAdvance)).unwrap();
        }
    }
    s.apply(declined, 20, tx(Service::Decline)).unwrap();
    for who in &volunteers {
        if who != declined && who != silent && s.service_invitation(who).is_some() {
            s.apply(who, 20, tx(Service::Available)).unwrap();
        }
    }
    let mut delayed = restart(&s);
    refuse(
        &mut delayed,
        &funder,
        21,
        tx(Service::Seal),
        Error::Capacity,
    );
    let quiet = delayed.participation_report_at(32).unwrap();
    assert_eq!((quiet.prepaid.declined, quiet.ordinary.available), (1, 1));
    assert_eq!((quiet.before_seal, quiet.after_seal), (1, 0));
    assert_eq!(quiet.prepaid.paid, 16);

    // A missing response can postpone sealing, but cannot promote another
    // alternate, reroll the draw or change anyone's treatment.
    s.apply(silent, 21, tx(Service::Available)).unwrap();
    s.apply(&funder, 21, tx(Service::Seal)).unwrap();
    delayed.apply(silent, 26, tx(Service::Available)).unwrap();
    delayed.apply(silent, 26, tx(Service::Seal)).unwrap();
    let mut delayed = restart(&delayed);
    let mut seated = Vec::new();
    for who in &volunteers {
        assert_eq!(s.service_invitation(who), delayed.service_invitation(who));
        if who == declined || s.service_invitation(who).is_none() {
            continue;
        }
        s.apply(&account(2), 27, tx(Service::Attend(who.clone())))
            .unwrap();
        delayed
            .apply(&account(2), 27, tx(Service::Attend(who.clone())))
            .unwrap();
        seated.push(who);
    }
    assert_eq!(seated.len(), 4);
    assert_eq!(s, delayed);
    for who in seated {
        delayed.apply(who, 31, tx(Service::Reimburse)).unwrap();
    }
    refuse(
        &mut delayed,
        &funder,
        31,
        tx(Service::Refund),
        Error::Pending,
    );
    let report = delayed.participation_report_at(32).unwrap();
    assert_eq!((report.prepaid.invited, report.ordinary.invited), (2, 2));
    assert_eq!((report.prepaid.paid, report.ordinary.paid), (30, 44));
    assert_eq!((report.before_seal, report.after_seal), (1, 0));
    let refund = delayed.apply(&funder, 32, tx(Service::Refund)).unwrap();
    assert_eq!(refund.transfer, Some(transfer(&account(7), &funder, 36)));
    assert_eq!(restart(&delayed).escrow_balance(), Ok(0));
}

#[test]
fn cutoff_freezes_eligibility_even_if_general_standing_is_renewed() {
    use iroha_data_model::governance::types::{GovernanceAttemptId, ParliamentBody};

    let mut s = CivicStateV1::new(rules()).unwrap();
    let mut voter = authorization(12);
    voter.completed_services = 1;
    voter.valid_through = 25;
    let mut novice = authorization(13);
    novice.completed_services = 1;
    for row in [
        authorization(11),
        voter.clone(),
        novice.clone(),
        authorization(14),
    ] {
        accredit(&mut s, row);
    }
    s.apply(&account(11), 2, Act::Subscribe(20_000)).unwrap();
    for id in [12, 13] {
        s.apply(&account(id), 3, Act::ApplyForBacking).unwrap();
    }
    voter.completed_services = 2;
    voter.evidence = [70; 32];
    novice.completed_services = 2;
    novice.evidence = [71; 32];
    for row in [&voter, &novice] {
        accept_review(&mut s, 9, row);
    }
    // The effective time is the independent confirmation, even if both
    // enrollees signed identical corrections before the inclusive cutoff.
    s.apply(&account(2), 10, Act::Confirm(voter.clone()))
        .unwrap();
    refuse(&mut s, &account(2), 11, Act::Confirm(novice), Error::Closed);
    s.apply(&account(13), 11, Act::CancelReview(account(13)))
        .unwrap();
    for correction in [
        AccreditationV1 {
            service_eligible: false,
            evidence: [72; 32],
            ..voter.clone()
        },
        AccreditationV1 {
            valid_through: 24,
            evidence: [73; 32],
            ..voter.clone()
        },
    ] {
        accept_review(&mut s, 11, &correction);
        refuse(
            &mut s,
            &account(2),
            11,
            Act::Confirm(correction),
            Error::Closed,
        );
        s.apply(&account(12), 11, Act::CancelReview(account(12)))
            .unwrap();
    }
    // The cutoff does not block unrelated corrections or general renewals.
    let mut outside = authorization(14);
    outside.service_eligible = false;
    outside.evidence = [74; 32];
    accept_review(&mut s, 12, &outside);
    s.apply(&account(2), 12, Act::Confirm(outside)).unwrap();
    let renewed = AccreditationV1 {
        valid_through: 900,
        evidence: [75; 32],
        delegate: Some((account(14), [76; 32])),
        ..voter.clone()
    };
    accept_review(&mut s, 12, &renewed);
    s.apply(&account(2), 12, Act::Confirm(renewed.clone()))
        .unwrap();
    let mut s = restart(&s);
    s.draw(&network(), 19, [4; 32], 19).unwrap();
    s.apply(&account(11), 19, Act::RecordDraw).unwrap();
    let electorate = |state: &CivicStateV1, height| {
        state
            .proposed_electorate(
                GovernanceAttemptId::new([80; 32]),
                ParliamentBody::ReviewPanel,
                height,
            )
            .unwrap()
    };
    let snapshot = electorate(&s, 25);
    assert_eq!(snapshot.candidates, [account(12)]);
    let late = AccreditationV1 {
        completed_services: 1,
        evidence: [77; 32],
        ..renewed.clone()
    };
    accept_review(&mut s, 20, &late);
    refuse(&mut s, &account(2), 20, Act::Confirm(late), Error::Closed);
    assert_eq!(electorate(&restart(&s), 25), snapshot);
    s.apply(&account(12), 26, Act::CancelReview(account(12)))
        .unwrap();
    assert_eq!(s.accredited(&account(12)), Ok(&renewed));
    assert!(electorate(&restart(&s), 26).candidates.is_empty());
    let mut tampered = s;
    tampered
        .accreditation
        .get_mut(&account(13))
        .unwrap()
        .completed_services = 2;
    assert_eq!(tampered.validate(), Err(Error::Evidence));
}

#[test]
fn corrected_ineligible_applicants_cannot_enter_either_draw_by_renewing_late() {
    let mut s = CivicStateV1::new(rules()).unwrap();
    for id in [10, 20, 21, 22, 23, 24, 25] {
        accredit(&mut s, authorization(id));
    }
    s.apply(&account(10), 2, Act::Service(Service::Fund))
        .unwrap();
    s.apply(&account(10), 2, Act::Subscribe(60_000)).unwrap();
    for id in 20..=25 {
        if id != 22 {
            s.apply(&account(id), 3, Act::ApplyForBacking).unwrap();
        }
        s.apply(&account(id), 3, Act::Service(Service::Enroll))
            .unwrap();
    }
    for row in [
        AccreditationV1 {
            service_eligible: false,
            evidence: [31; 32],
            ..authorization(20)
        },
        AccreditationV1 {
            valid_through: 18,
            evidence: [32; 32],
            ..authorization(21)
        },
    ] {
        accept_review(&mut s, 10, &row);
        s.apply(&account(2), 10, Act::Confirm(row)).unwrap();
    }
    let renewal = authorization(21);
    accept_review(&mut s, 11, &renewal);
    s.apply(&account(2), 11, Act::Confirm(renewal)).unwrap();
    let service_only = AccreditationV1 {
        service_eligible: false,
        evidence: [33; 32],
        ..authorization(22)
    };
    accept_review(&mut s, 11, &service_only);
    refuse(
        &mut s,
        &account(2),
        11,
        Act::Confirm(service_only.clone()),
        Error::Closed,
    );
    let mut s = restart(&s);
    s.draw(&network(), 19, [4; 32], 19).unwrap();
    s.apply(&account(10), 19, Act::RecordDraw).unwrap();
    for id in 20..=25 {
        assert_eq!(s.backed(&account(id)), id >= 23);
        assert_eq!(s.service_invitation(&account(id)).is_some(), id >= 22);
    }
    // A service-only volunteer may correct general standing once the trial
    // ends. Its old invitations and their denominators remain unchanged.
    s.apply(&account(2), 32, Act::Confirm(service_only))
        .unwrap();
    let prior = s.participation_report_at(32).unwrap();
    assert_eq!((prior.prepaid.invited, prior.ordinary.invited), (2, 2));
    s.apply(&account(10), 34, Act::Service(Service::Purge))
        .unwrap();
    assert_eq!(restart(&s).participation_report_at(34), Ok(prior));
}

#[test]
fn proposed_sortition_freezes_distinct_registration_and_election_decisions() {
    use iroha_data_model::governance::types::{
        GovernanceAttemptId, ParliamentBody, checked_parliament_candidate_root_v1,
    };
    let attempt = GovernanceAttemptId::new([4; 32]);
    let body = ParliamentBody::ReviewPanel;
    let mut s = CivicStateV1::new(rules()).unwrap();
    let applicant = account(12);
    let sponsor = account(11);
    accredit(&mut s, authorization(11));
    accredit(&mut s, authorization(12));
    let mut novice = authorization(13);
    novice.completed_services = 1;
    accredit(&mut s, novice);
    s.apply(&sponsor, 2, Act::Subscribe(20_000)).unwrap();
    for signer in [&applicant, &account(13)] {
        s.apply(signer, 3, Act::ApplyForBacking).unwrap();
    }
    assert_eq!(
        s.proposed_electorate(attempt, body, 20),
        Err(Error::Pending)
    );
    s.draw(&network(), 19, [4; 32], 19).unwrap();
    s.apply(&sponsor, 19, Act::RecordDraw).unwrap();
    assert!(s.proposed_registration(&sponsor, 19).is_none());
    let backed = s.proposed_registration(&applicant, 19).unwrap();
    assert!(!backed.personal);
    assert_eq!((backed.since, backed.withdraw_from), (19, 749));
    assert_eq!(s.proposed_electorate(attempt, body, 18), Err(Error::Stale));
    assert!(
        s.proposed_electorate(attempt, body, 24)
            .unwrap()
            .candidates
            .is_empty()
    );
    let snapshot = s.proposed_electorate(attempt, body, 25).unwrap();
    assert_eq!(snapshot.candidates, [applicant.clone()]);
    assert_eq!(
        snapshot.candidate_root,
        checked_parliament_candidate_root_v1(attempt, body, &snapshot.candidates).unwrap()
    );
    assert_eq!(
        restart(&s).proposed_electorate(attempt, body, 25).unwrap(),
        snapshot
    );
    let mut higher = s.clone();
    higher.policy.experiment.as_mut().unwrap().election_floor = 10_001;
    assert!(higher.proposed_registration(&applicant, 25).is_some());
    assert!(
        higher
            .proposed_electorate(attempt, body, 25)
            .unwrap()
            .candidates
            .is_empty()
    );
    assert!(
        s.proposed_electorate(attempt, body, 749)
            .unwrap()
            .candidates
            .is_empty()
    );
    s.apply(&applicant, 749, Act::SubstitutePersonalBond)
        .unwrap();
    let personal = s.proposed_registration(&applicant, 749).unwrap();
    assert!(personal.personal);
    assert_eq!((personal.since, personal.withdraw_from), (19, 751));
    assert_eq!(
        s.proposed_electorate(attempt, body, 749)
            .unwrap()
            .candidates,
        snapshot.candidates
    );
    assert!(
        s.proposed_electorate(attempt, body, 1501)
            .unwrap()
            .candidates
            .is_empty()
    );
}

#[test]
fn accreditation_includes_the_last_valid_height() {
    let mut civic = CivicStateV1::new(rules()).unwrap();
    let registrar = civic.policy().registrar.account.clone();
    let mut row = authorization(10);
    row.valid_through = 16;
    refuse(
        &mut civic,
        &registrar,
        17,
        Act::Accredit(row.clone()),
        Error::Expired,
    );
    row.valid_through = 17;
    let receipt = civic
        .apply(&registrar, 17, Act::Accredit(row.clone()))
        .unwrap();
    assert_eq!(receipt.height, 17);
    assert_eq!(receipt.transfer, None);
    assert_eq!(civic.height, 17);
    assert_eq!(civic.pending.get(&row.holder.account), Some(&row));
}

fn pulse_state() -> crate::state::State {
    crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    )
}

#[test]
fn pulse_refresh_checks_the_committed_slot_before_the_draw() {
    let state = pulse_state();
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(5).unwrap(),
        None,
        None,
        1_000,
        0,
    ));
    let mut tx = block.transaction();
    crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut tx, 20);

    for (slot, expected) in [
        (18, Err(Error::InvalidTerms)),
        (19, Ok(CivicObservationV1::default())),
    ] {
        let mut policy = rules();
        policy.experiment.as_mut().unwrap().slot = slot;
        let mut civic = CivicStateV1::new(policy).unwrap();
        let before = civic.clone();
        assert_eq!(civic.sync_pulse(&tx), expected);
        assert_eq!(civic, before);
    }
}

#[test]
fn a_missing_indexed_pulse_refuses_civic_synchronization() {
    use crate::state::StateReadOnly;

    let mut civic = CivicStateV1::new(rules()).unwrap();
    let slot = civic.policy().experiment.unwrap().slot;
    let state = pulse_state();
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(slot).unwrap(),
        None,
        None,
        1_000,
        0,
    ));
    let mut tx = block.transaction();
    let key = (
        BeaconSessionId::for_network_checked_v1(tx.network_id()).unwrap(),
        slot,
    );
    tx.world.global_beacon_pulse_slots.insert(key, [9; 32]);
    let before = civic.clone();
    assert_eq!(civic.sync_pulse(&tx), Err(Error::Evidence));
    assert_eq!(civic, before);

    // No indexed pulse is distinct from a dangling index entry.
    assert_eq!(
        tx.world.global_beacon_pulse_slots.remove(key),
        Some([9; 32])
    );
    assert_eq!(civic.sync_pulse(&tx), Ok(CivicObservationV1::default()));
    let receipt = civic
        .apply(
            &account(1),
            tx.block_height(),
            Act::Accredit(authorization(10)),
        )
        .unwrap();
    assert_eq!(receipt.height, slot);
}

#[test]
fn replay_refuses_a_draw_without_a_committed_native_pulse() {
    let mut s = CivicStateV1::new(rules()).unwrap();
    let world = crate::state::World::default();
    let view = world.view();
    let empty = CivicObservationV1::default();
    s.replay_pulse(&view, &network(), 19, &empty).unwrap();
    let uncommitted = CivicObservationV1 {
        pulse: Some((19, [4; 32])),
        holds: None,
    };
    assert_eq!(
        s.replay_pulse(&view, &network(), 19, &uncommitted),
        Err(Error::Evidence)
    );
    assert_eq!(
        s.replay_pulse(&view, &network(), 749, &empty),
        Err(Error::Evidence)
    );
    assert!(s.backing.draw.is_none());
}

#[test]
fn i17_nonresponding_treasury_cannot_lock_the_reserve_after_intake() {
    let (mut s, _) = setup_case(true, None);
    let refund = s
        .apply(&account(90), 501, Act::ReturnInvestigationFunds)
        .unwrap();
    assert_eq!(
        refund.transfer,
        Some(transfer(&s.policy.escrow, &account(9), 30))
    );
    assert!(!restart(&s).outstanding_obligations());
}

#[test]
fn i17_nonresponding_service_funder_cannot_lock_unused_expenses() {
    let (mut s, _) = setup_case(false, None);
    s.apply(&account(18), 3, Act::Service(Service::Fund))
        .unwrap();
    let cash = s.escrow_balance().unwrap();
    let refund = s
        .apply(&account(90), 32, Act::Service(Service::Refund))
        .unwrap();
    assert_eq!(
        refund.transfer,
        Some(transfer(&s.policy.escrow, &account(18), cash))
    );
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}

#[test]
fn i17_unpublished_hearing_has_a_terminal_deadline() {
    let (mut s, case) = setup_case(true, None);
    s.apply(
        &account(10),
        3,
        petition(case, Step::File(Box::new(filing()))),
    )
    .unwrap();
    s.apply(&account(16), 4, petition(case, Step::Support))
        .unwrap();
    s.apply(&account(3), 5, petition(case, Step::Hear)).unwrap();
    let mut s = restart(&s);
    let by = s.petition_status(case).unwrap().hearing_by.unwrap();
    assert_eq!(by, 5 + s.policy.completion_blocks);
    refuse(
        &mut s,
        &account(90),
        by,
        petition(case, Step::Lapse),
        Error::Pending,
    );
    refuse(
        &mut s,
        &account(10),
        by + 1,
        petition(
            case,
            Step::Publish(PublicationV1 {
                content: [91; 32],
                kind: MaterialKindV1::Proposal,
            }),
        ),
        Error::Expired,
    );
    let receipt = s
        .apply(&account(90), 2_000, petition(case, Step::Lapse))
        .unwrap();
    assert_eq!(receipt.petition.unwrap().phase, Phase::Lapsed);
    assert_eq!(receipt.transfer, None);
    assert_eq!(s.escrow_balance(), Ok(30));
    let mut s = restart(&s);
    let refund = s
        .apply(&account(90), 2_001, Act::ReturnInvestigationFunds)
        .unwrap();
    assert_eq!(
        refund.transfer,
        Some(transfer(&s.policy.escrow, &account(9), 30))
    );
    assert!(!restart(&s).outstanding_obligations());
}

#[test]
fn i17_nonresponding_subscriber_can_be_repaid_by_a_third_party() {
    let (mut s, _) = setup_case(false, None);
    let donor = account(17);
    s.apply(&donor, 3, Act::Subscribe(1)).unwrap();
    s.refresh_holds(750, |_| false);
    let r = s
        .apply(&account(90), 750, Act::ReturnSubscription(donor.clone()))
        .unwrap();
    assert_eq!(r.transfer, Some(transfer(&s.policy.escrow, &donor, 1)));
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}

#[test]
fn i17_nonresponding_bond_owner_receives_only_their_released_bond() {
    let (mut s, _) = setup_case(false, None);
    let owner = account(10);
    s.apply(&account(17), 3, Act::Subscribe(10_000)).unwrap();
    s.apply(&owner, 4, Act::ApplyForBacking).unwrap();
    s.draw(&network(), 19, [4; 32], 19).unwrap();
    s.apply(&owner, 19, Act::RecordDraw).unwrap();
    s.refresh_holds(749, |_| true);
    s.apply(&owner, 749, Act::SubstitutePersonalBond).unwrap();
    s.refresh_holds(751, |_| false);
    let r = s
        .apply(&account(90), 751, Act::ReleasePersonalBond(owner.clone()))
        .unwrap();
    assert_eq!(r.transfer, Some(transfer(&s.policy.escrow, &owner, 10_000)));
    assert_eq!(restart(&s).escrow_balance(), Ok(10_000));
}
