//! Replay an unfunded petition through extinction and discharge, checking
//! the original standing and the administration reserve independently.
use super::*;
use crate::{governance::economic_participation::CivicObservationV1, state::World};
use iroha_data_model::NetworkId;
use journal::{CivicStep, Replay};

fn officer(i: u8) -> OfficerV1 {
    OfficerV1 {
        account: actor(i),
        group: [i; 32],
    }
}

pub(super) fn setup() -> (MandateV1, CivicStateV1) {
    let mut m = sample_mandate();
    let mut reviewers = vec![officer(23), officer(24)];
    reviewers.sort_unstable_by(|a, b| a.account.cmp(&b.account));
    let policy = CivicPolicyV1 {
        escrow: m.custody(),
        registrar: officer(20),
        auditor: officer(21),
        agenda: officer(22),
        reviewers,
        review_quorum: 2,
        threshold: 1,
        filing_interval: 3,
        filing_end: m.review,
        decision_blocks: 5,
        max_deferrals: 1,
        appeal_blocks: 6,
        investigation_cost: 30,
        investigation_treasury: officer(25),
        procedure: [42; 32],
        experiment: None,
    };
    m.civic_policy = Some(frame(&policy).unwrap());
    m.validate().unwrap();
    (m, CivicStateV1::new(policy).unwrap())
}

fn request(m: &MandateV1, prior: u64, action: ActionV1) -> OperationV1 {
    OperationV1 {
        operation: digest(&(prior, action.clone())).unwrap(),
        facility: m.facility,
        mandate: m.id().unwrap(),
        business: m.facility,
        prior,
        action,
    }
}

fn administer(book: &mut Book, signer: &AccountId, action: ActionV1) -> Result<Vec<Cash>> {
    let m = book.terms.clone();
    let mut op = request(&m, book.revision, action);
    if let ActionV1::Apply(order) = &op.action {
        op.business = order.order;
        op.prior = 0;
    }
    Ok(apply_entry(book, &m, signer, &op, None, 14, CivicStep::default())?.cash)
}

#[test]
fn civic_cash_is_private_across_facility_heads_and_financial_receipts() {
    let world = World::default();
    let mut block = world.block();
    let (m, mut civic) = setup();
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(m.root),
    ));
    let mut replay = Replay::new(&m, 9).unwrap();
    let mut book = Book::new(&m).unwrap();
    let expected = TotalsV1 {
        administration: m.limits.administration,
        custody: m.limits.administration,
        ..TotalsV1::default()
    };
    let command = |a: CivicActionV1| ActionV1::Civic(frame(&a).unwrap());
    let terms = order(&m);
    let mut application = request(&m, 0, ActionV1::Apply(terms.clone()));
    application.business = terms.order;
    let treasury = civic.policy().investigation_treasury.account.clone();
    let after = m.review + 1;
    // Two financial receipts bracket a single private deposit. The later
    // refund restores gross custody without changing either public snapshot.
    for (signer, height, op, escrow) in [
        (
            m.manager.clone(),
            10,
            request(&m, 0, ActionV1::FundAdministration),
            0,
        ),
        (
            treasury.clone(),
            11,
            request(&m, 1, command(CivicActionV1::FundInvestigations(30))),
            30,
        ),
        (terms.producer, 12, application, 30),
        (
            treasury,
            after,
            request(&m, 2, command(CivicActionV1::ReturnInvestigationFunds)),
            0,
        ),
    ] {
        let had_service = civic.outstanding_obligations();
        let outcome = if let ActionV1::Civic(bytes) = &op.action {
            Some(
                civic
                    .apply(&signer, height, CivicActionV1::from_frame(bytes).unwrap())
                    .unwrap(),
            )
        } else {
            None
        };
        let observation = outcome.as_ref().map(|_| CivicObservationV1::default());
        let accepted = apply_entry(
            &mut book,
            &m,
            &signer,
            &op,
            None,
            height,
            CivicStep {
                had_service,
                outcome,
            },
        )
        .unwrap();
        let entry = Entry {
            active: m.id().unwrap(),
            signer,
            request: op,
            cash: accepted.cash,
            observation,
        };
        let receipt = accepted.receipt;
        if height == 12 {
            let mut leaked = receipt.clone();
            leaked.totals = book.totals;
            assert_eq!(
                replay.verify(&block, &network, &m, &entry, &leaked),
                Err(R::Evidence)
            );
        }
        replay
            .verify(&block, &network, &m, &entry, &receipt)
            .unwrap();
        assert_eq!(replay.book, book);
        assert_eq!(book.civic_balance, escrow);
        assert_eq!(book.totals.custody, expected.custody + escrow);
        if receipt.civic.is_some() {
            assert_eq!(receipt.totals, book.totals);
        }
        block
            .economic_records
            .insert(key("book", m.facility), encode(&book).unwrap());
        let head = reads::FacilityReadV1::project(
            network,
            height,
            m.facility,
            summary(&block, m.facility).unwrap(),
        )
        .unwrap()
        .head
        .unwrap();
        assert_eq!(head.totals, expected);
        let public =
            reads::ReceiptReadV1::project(network, after, receipt.operation, Some(receipt))
                .unwrap()
                .receipt
                .unwrap();
        assert_eq!(public.totals, observation.is_none().then_some(expected));
    }
    for invalid in [1, book.totals.custody + 1] {
        book.civic_balance = invalid;
        block
            .economic_records
            .insert(key("book", m.facility), encode(&book).unwrap());
        assert_eq!(summary(&block, m.facility), Err(R::Evidence));
    }
}

#[test]
fn i17_replacement_locks_fresh_money_then_refunds_the_original_owner_once() {
    use ActionV1::{Apply, CloseAdministration, FundAdministration};
    let m = sample_mandate();
    let mut b = Book::new(&m).unwrap();
    let funded = request(&m, 0, FundAdministration);
    apply_entry(
        &mut b,
        &m,
        &m.manager,
        &funded,
        None,
        10,
        CivicStep::default(),
    )
    .unwrap();
    let (stopped, stop) = change(&m, EconomicActionV1::Terminate, 11);
    let (next, transfer) = change(&stopped, EconomicActionV1::Transfer, 12);
    b.successor(&stop, &stopped).unwrap();
    b.successor(&transfer, &next).unwrap();
    let snapshot = b.clone();
    let terms = order(&next);
    assert!(!b.exposure().administration_ready);
    assert_eq!(
        administer(&mut b, &terms.producer, Apply(terms.clone())),
        Err(R::Closed)
    );
    assert_eq!(
        administer(&mut b, &m.manager, FundAdministration),
        Err(R::Unauthorized)
    );
    assert_eq!(
        administer(&mut b, &next.manager, CloseAdministration),
        Err(R::Pending)
    );
    assert_eq!(b, snapshot);
    let mut exit = b.clone();
    assert_eq!(
        exit.close_administration(&m.manager, 14, true),
        Err(R::Pending)
    );
    assert_eq!(exit, snapshot);
    assert_eq!(
        administer(&mut exit, &m.manager, CloseAdministration),
        Ok(vec![Cash::Pay(m.manager.clone(), 180)])
    );
    assert_eq!(exit.totals.custody, 0);
    assert!(!exit.administration_ready());
    assert_eq!(
        administer(&mut exit, &next.manager, FundAdministration),
        Ok(vec![Cash::Lock(180)])
    );
    assert_eq!(
        administer(&mut b, &next.manager, FundAdministration),
        Ok(vec![Cash::Lock(180), Cash::Pay(m.manager.clone(), 180)])
    );
    assert!(b.administration_ready());
    assert_eq!(b.administrator.as_ref(), Some(&next.manager));
    assert_eq!(b.totals, snapshot.totals);
    assert_eq!(b.totals, exit.totals);
    assert_eq!(
        administer(&mut b, &next.manager, FundAdministration),
        Err(R::Duplicate)
    );
    assert_eq!(
        administer(&mut b, &terms.producer, Apply(terms.clone())),
        Ok(vec![])
    );
    assert_eq!(
        b.close_administration(&next.manager, 501, false),
        Err(R::Pending)
    );
}

#[test]
fn i17_amendment_cannot_reuse_consent_even_after_a_pause_and_resume() {
    let (m, _) = setup();
    let mut b = Book::new(&m).unwrap();
    let initial = request(&m, 0, ActionV1::FundAdministration);
    apply_entry(
        &mut b,
        &m,
        &m.manager,
        &initial,
        None,
        10,
        CivicStep::default(),
    )
    .unwrap();
    let (mut amended, mut change_terms) = change(&m, EconomicActionV1::Amend, 11);
    amended.expires += 10;
    change_terms.mandate = amended.id().unwrap();
    b.successor(&change_terms, &amended).unwrap();
    let (pause, stop) = change(&amended, EconomicActionV1::Suspend, 12);
    let (resumed, resume) = change(&pause, EconomicActionV1::Resume, 13);
    b.successor(&stop, &pause).unwrap();
    b.successor(&resume, &resumed).unwrap();
    let mut b: Book = read_frame(&frame(&b).unwrap()).unwrap();
    assert!(!b.administration_ready());
    for action in [
        CivicActionV1::FundInvestigations(30),
        CivicActionV1::Service(ServiceActionV1::Enroll),
        CivicActionV1::Petition(PetitionCommandV1 {
            case: [3; 32],
            step: PetitionStepV1::Defer([1; 32]),
        }),
    ] {
        let op = request(
            &resumed,
            b.revision,
            ActionV1::Civic(frame(&action).unwrap()),
        );
        let step = CivicStep {
            had_service: false,
            outcome: Some(CivicReceiptV1 {
                height: 14,
                petition: None,
                transfer: None,
            }),
        };
        assert!(matches!(
            apply_entry(&mut b, &resumed, &m.manager, &op, None, 14, step),
            Err(R::Closed)
        ));
    }
    assert_eq!(
        administer(&mut b, &m.manager, ActionV1::FundAdministration),
        Ok(vec![])
    );
    assert!(b.administration_ready());
    assert_eq!(b.totals.administration, 180);
    assert_eq!(b.totals.custody, 180);
    assert_eq!(
        b.close_administration(&m.manager, 501, false),
        Err(R::Pending)
    );
    assert_eq!(
        b.close_administration(&actor(45), 511, false),
        Ok(Cash::Pay(m.manager, 180))
    );
}

#[test]
fn i17_a_zero_cash_appeal_keeps_paid_administration_through_termination() {
    let world = World::default();
    let view = world.view();
    let (m, mut civic) = setup();
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::prehashed(m.root),
    ));
    let mut replay = Replay::new(&m, 9).unwrap();
    let mut book = Book::new(&m).unwrap();
    let mut operations = vec![(m.manager.clone(), 10, ActionV1::FundAdministration)];
    let command = |a: CivicActionV1| ActionV1::Civic(frame(&a).unwrap());
    for i in 10..=14 {
        let row = AccreditationV1 {
            holder: officer(i),
            subject: [i; 32],
            evidence: [i; 32],
            service_eligible: true,
            completed_services: 2,
            delegate: None,
            valid_through: 700,
        };
        operations.extend([
            (actor(20), 10, command(CivicActionV1::Accredit(row.clone()))),
            (actor(i), 10, command(CivicActionV1::Accept(row.clone()))),
            (actor(21), 10, command(CivicActionV1::Confirm(row))),
        ]);
    }
    let filing = FilingV1 {
        principal: actor(10),
        speaker: actor(11),
        borrower: actor(10),
        underwriter: actor(12),
        custodian: actor(13),
        attestor: actor(14),
        evidence: [55; 32],
    };
    let case = digest(&filing).unwrap();
    let petition = |step| command(CivicActionV1::Petition(PetitionCommandV1 { case, step }));
    operations.extend([
        (
            actor(10),
            11,
            petition(PetitionStepV1::File(Box::new(filing))),
        ),
        (actor(10), 12, petition(PetitionStepV1::Appeal([49; 32]))),
        (actor(10), 14, petition(PetitionStepV1::Withdraw([50; 32]))),
        (actor(10), 15, ActionV1::CloseAdministration),
    ]);
    // Even a procedurally valid case cannot incur duties without paid administration.
    let premature = request(&m, 0, operations[1].2.clone());
    let mut transient = civic.clone();
    let ActionV1::Civic(bytes) = &premature.action else {
        unreachable!()
    };
    let outcome = transient
        .apply(&actor(20), 10, CivicActionV1::from_frame(bytes).unwrap())
        .unwrap();
    assert!(matches!(
        apply_entry(
            &mut book,
            &m,
            &actor(20),
            &premature,
            None,
            10,
            CivicStep {
                had_service: false,
                outcome: Some(outcome)
            }
        ),
        Err(R::Closed)
    ));
    assert_eq!(book, replay.book);

    let (stopped, stop) = change(&m, EconomicActionV1::Terminate, 13);
    for (signer, height, action) in operations {
        if height == 14 {
            assert_eq!(civic.escrow_balance(), Ok(0));
            assert!(civic.outstanding_obligations());
            replay.advance(&stopped, &stop).unwrap();
            book.successor(&stop, &stopped).unwrap();
            let close = request(&stopped, book.revision, ActionV1::CloseAdministration);
            // Try to invent a closure after omitting the non-monetary service marker.
            let forged = apply_entry(
                &mut book.clone(),
                &stopped,
                &signer,
                &close,
                None,
                13,
                CivicStep::default(),
            )
            .unwrap();
            let entry = Entry {
                active: stopped.id().unwrap(),
                signer: signer.clone(),
                request: close,
                cash: forged.cash,
                observation: None,
            };
            assert_eq!(
                replay.verify(&view, &network, &stopped, &entry, &forged.receipt),
                Err(R::Pending)
            );
            assert_eq!(book, replay.book);
            assert_eq!(book.totals.administration, m.limits.administration);
        }
        let terms = if height < 13 { &m } else { &stopped };
        let op = request(terms, book.revision, action);
        let had_service = civic.outstanding_obligations();
        let mut observation = None;
        let outcome = if let ActionV1::Civic(bytes) = &op.action {
            observation = Some(CivicObservationV1::default());
            Some(
                civic
                    .apply(&signer, height, CivicActionV1::from_frame(bytes).unwrap())
                    .unwrap(),
            )
        } else {
            None
        };
        let accepted = apply_entry(
            &mut book,
            terms,
            &signer,
            &op,
            None,
            height,
            CivicStep {
                had_service,
                outcome,
            },
        )
        .unwrap();
        let entry = Entry {
            active: terms.id().unwrap(),
            signer,
            request: op,
            cash: accepted.cash,
            observation,
        };
        let entry: Entry = read_frame(&frame(&entry).unwrap()).unwrap();
        if entry.observation.is_some() {
            let mut missing = entry.clone();
            missing.observation = None;
            assert_eq!(
                replay.verify(&view, &network, terms, &missing, &accepted.receipt),
                Err(R::Evidence)
            );
            let mut changed = accepted.receipt.clone();
            changed.civic = None;
            assert_eq!(
                replay.verify(&view, &network, terms, &entry, &changed),
                Err(R::Evidence)
            );
            if height == 11 {
                let mut unauthorized = entry.clone();
                unauthorized.signer = actor(99);
                assert!(
                    replay
                        .verify(&view, &network, terms, &unauthorized, &accepted.receipt)
                        .is_err()
                );
            }
        }
        replay
            .verify(&view, &network, terms, &entry, &accepted.receipt)
            .unwrap();
        assert_eq!(replay.civic.as_ref(), Some(&civic));
        assert_eq!(replay.book, book);
    }
    assert!(!civic.outstanding_obligations());
    assert_eq!(book.totals.custody, 0);
    assert!(book.administrator.is_none());
}

#[test]
fn i01_compelled_hearing_can_receive_its_budget_after_review() {
    let (m, mut civic) = setup();
    let mut b = Book::new(&m).unwrap();
    administer(&mut b, &m.manager, ActionV1::FundAdministration).unwrap();
    let filing = FilingV1 {
        principal: actor(10),
        speaker: actor(11),
        borrower: actor(10),
        underwriter: actor(12),
        custodian: actor(13),
        attestor: actor(14),
        evidence: [55; 32],
    };
    let case = digest(&filing).unwrap();
    let petition = |step| CivicActionV1::Petition(PetitionCommandV1 { case, step });
    let reason = [49; 32];
    let endorse = petition(PetitionStepV1::OrderHearing(
        digest(&(case, reason)).unwrap(),
    ));
    let mut actions = Vec::new();
    for i in 10..=14 {
        let row = AccreditationV1 {
            holder: officer(i),
            subject: [i; 32],
            evidence: [i; 32],
            service_eligible: true,
            completed_services: 2,
            delegate: None,
            valid_through: 700,
        };
        actions.extend([
            (20, 14, CivicActionV1::Accredit(row.clone())),
            (i, 14, CivicActionV1::Accept(row.clone())),
            (21, 14, CivicActionV1::Confirm(row)),
        ]);
    }
    let end = m.review;
    actions.extend([
        (10, end, petition(PetitionStepV1::File(Box::new(filing)))),
        (10, end + 1, petition(PetitionStepV1::Appeal(reason))),
        (23, end + 2, endorse.clone()),
        (25, end + 4, CivicActionV1::FundInvestigations(30)),
        (24, end + 5, endorse.clone()),
    ]);
    for (who, h, action) in actions {
        if h == end + 4 {
            assert_eq!(
                civic.apply(&actor(24), h - 1, endorse.clone()),
                Err(R::Capacity)
            );
        }
        let op = request(&m, b.revision, ActionV1::Civic(frame(&action).unwrap()));
        let had_service = civic.outstanding_obligations();
        let signer = actor(who);
        let outcome = Some(civic.apply(&signer, h, action).unwrap());
        let result = apply_entry(
            &mut b,
            &m,
            &signer,
            &op,
            None,
            h,
            CivicStep {
                had_service,
                outcome,
            },
        );
        let accepted = result.unwrap_or_else(|e| panic!("refused at height {h}: {e:?}"));
        if h == end + 4 {
            assert_eq!(accepted.cash, vec![Cash::Lock(30)]);
        }
    }
    assert_eq!(
        civic.petition_status(case).unwrap().phase,
        PetitionPhaseV1::Hearing
    );
    assert_eq!(b.civic_balance, 30);
}
