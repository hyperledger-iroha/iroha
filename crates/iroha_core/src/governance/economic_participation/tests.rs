//! C1, C2 and E1. The real anonymous attempt driver exercises C3 separately.

use super::*;
use CivicActionV1 as Act;
use PetitionPhaseV1 as Phase;
use PetitionStepV1 as Step;
use ServiceActionV1 as Service;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::block::BlockHeader;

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

fn accredit(s: &mut CivicStateV1, row: AccreditationV1) {
    s.apply(&account(1), 1, Act::Accredit(row.clone())).unwrap();
    s.apply(&row.holder.account, 1, Act::Accept(row.clone()))
        .unwrap();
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
    refuse(
        &mut s,
        &account(10),
        512,
        Act::ReturnInvestigationFunds,
        Error::Unauthorized,
    );
    let receipt = s
        .apply(&treasury, 512, Act::ReturnInvestigationFunds)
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
fn i01_i06_i08_outsider_can_compel_an_independent_funded_hearing_not_an_award() {
    use MaterialKindV1 as Kind;
    let (mut s, case) = setup_case(true, Some(4));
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
    let remedy = step(Step::OrderHearing(digest(&(case, appeal)).unwrap()));
    refuse(&mut s, &account(4), 14, remedy.clone(), Error::Conflict);
    refuse(&mut s, &account(3), 14, remedy.clone(), Error::Unauthorized);
    s.apply(&account(5), 14, remedy.clone()).unwrap();
    refuse(&mut s, &account(5), 14, remedy.clone(), Error::Duplicate);
    assert_eq!(s.petition_status(case).unwrap().phase, Phase::Appealed);
    let mut s = restart(&s);
    let ordered = s.apply(&account(6), 15, remedy).unwrap();
    assert_eq!(ordered.transfer, None);
    assert_eq!(ordered.petition.unwrap().phase, Phase::Hearing);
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
    refuse(
        &mut s,
        &account(2),
        16,
        step(Step::Close(old)),
        Error::Evidence,
    );
    s.apply(&account(2), 16, step(Step::AttestAvailable(old)))
        .unwrap();
    s.apply(&account(12), 17, publish(Kind::Response([4; 32]), 7))
        .unwrap();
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
    let result = s.apply(&account(2), 17, step(Step::Close(fresh))).unwrap();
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
    s.apply(&account(17), 1_501, Act::ReturnSubscription)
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
fn c1_i12_subscription_has_no_nomination_power_and_substitution_preserves_tenure() {
    let mut s = CivicStateV1::new(rules()).unwrap();
    accredit(&mut s, authorization(10));
    let applicants = (20..120)
        .map(|i| {
            accredit(&mut s, authorization(i));
            account(i)
        })
        .collect::<Vec<_>>();
    let sponsor = account(10);
    let funding = s.apply(&sponsor, 2, Act::Subscribe(100_000)).unwrap();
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
        Act::ReturnSubscription,
        Error::Pending,
    );
    refuse(&mut s, &sponsor, 12, Act::Subscribe(10_000), Error::Closed);
    assert_eq!(s.draw(&network(), 20, [4; 32]), Err(Error::Stale));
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
    s.draw(&network(), 19, [4; 32]).unwrap();
    for candidate in [&mut s, &mut restarted] {
        candidate.apply(&sponsor, 19, Act::RecordDraw).unwrap();
        assert_eq!(
            candidate.draw(&network(), 19, [5; 32]),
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
        Act::ReturnSubscription,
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
    refuse(
        &mut s,
        retained,
        749,
        Act::SubstitutePersonalBond,
        Error::Duplicate,
    );
    let release = s.apply(&sponsor, 749, Act::ReturnSubscription).unwrap();
    assert_eq!(
        release.transfer,
        Some(transfer(&account(7), &sponsor, 100_000))
    );
    assert_eq!(s.escrow_balance(), Ok(10_000));
    refuse(
        &mut s,
        &sponsor,
        749,
        Act::ReturnSubscription,
        Error::Unauthorized,
    );
    let mut s = restart(&s);
    s.refresh_holds(751, |member| member == retained);
    refuse(
        &mut s,
        retained,
        751,
        Act::ReleasePersonalBond,
        Error::Pending,
    );
    s.refresh_holds(752, |_| false);
    s.apply(retained, 752, Act::ReleasePersonalBond).unwrap();
    assert!(!s.eligible_for_service(retained, 752));
    assert_eq!(s.escrow_balance(), Ok(0));
    restart(&s);
}

#[test]
fn c2_last_boat_replacement_never_changes_the_original_denominator() {
    for (rule, leave_early) in [
        (PanelRuleV1::Binding, true),
        (PanelRuleV1::Binding, false),
        (PanelRuleV1::AdvisoryWithReplacement, false),
    ] {
        let mut policy = rules();
        policy.experiment.as_mut().unwrap().panel = rule;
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
        s.draw(&network(), 19, [9; 32]).unwrap();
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
        let leaving = &original[0];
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
        assert_eq!(s.participation_report(), Err(Error::Pending));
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
        let substitutes = volunteers
            .iter()
            .filter(|id| s.service_invitation(id) == Some((false, true)))
            .count();
        assert_eq!(
            substitutes,
            usize::from(leave_early || rule == PanelRuleV1::AdvisoryWithReplacement)
        );
        let balance = s.escrow_balance().unwrap();
        let refund = s.apply(&funder, 32, tx(Service::Refund)).unwrap();
        assert_eq!(
            refund.transfer,
            Some(transfer(&account(7), &funder, balance))
        );
        let totals = s.participation_report().unwrap();
        assert_eq!((totals.prepaid.invited, totals.ordinary.invited), (2, 2));
        assert_eq!(totals.prepaid.completed + totals.ordinary.completed, 3);
        assert_eq!(totals.prepaid.unanswered + totals.ordinary.unanswered, 1);
        assert_eq!(totals.prepaid.paid + totals.ordinary.paid + balance, 132);
        assert_eq!(totals.before_seal, u16::from(leave_early));
        assert_eq!(
            totals.after_seal,
            u16::from(!leave_early && rule == PanelRuleV1::AdvisoryWithReplacement)
        );
        assert_eq!(s.escrow_balance(), Ok(0));
        refuse(&mut s, &funder, 33, tx(Service::Purge), Error::Pending);
        s.apply(&funder, 34, tx(Service::Purge)).unwrap();
        assert!(
            original
                .iter()
                .all(|person| s.service_invitation(person).is_none())
        );
        assert_eq!(restart(&s).participation_report(), Ok(totals));
    }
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
    s.draw(&network(), 19, [4; 32]).unwrap();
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
