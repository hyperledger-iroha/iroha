//! Replay an unfunded petition through extinction and discharge, checking
//! the original standing and the administration reserve independently.
use super::*;
use crate::{governance::economic_participation::CivicObservationV1, state::World};
use iroha_data_model::{NetworkId, asset::AssetValue};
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
        completion_blocks: 32,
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

// Exercise the actual preparation path against disposable World rows. The caller
// can inspect proposed writes without publishing cash legs or a checkpoint.
fn prepare_civic(
    state: &crate::state::State,
    book: &Book,
    civic: Option<&CivicStateV1>,
    height: u64,
    signer: &AccountId,
    op: &OperationV1,
) -> Result<(Book, CivicStateV1, CivicReceiptV1)> {
    use iroha_data_model::block::BlockHeader;

    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(height).unwrap(),
        None,
        None,
        height * 1_000,
        0,
    ));
    let mut tx = block.transaction();
    let m = &book.terms;
    let rows = &mut tx.world.economic_records;
    rows.insert(key("terms", m.id()?), encode(m)?);
    rows.insert(key("book", m.facility), encode(book)?);
    rows.insert(key("custody", digest(&m.custody())?), encode(&m.facility)?);
    if let Some(row) = civic {
        rows.insert(key("civic", m.facility), encode(row)?);
        if row.outstanding_obligations() {
            rows.insert(key("service", m.facility), encode(&m.facility)?);
        }
    }
    // The vault holds exactly the custody that the book records.
    tx.world.assets.insert(
        AssetId::new(m.currency.asset.clone(), m.custody()),
        AssetValue::new(quantity(book.totals.custody, m.currency.scale)?),
    );
    let result = prepare(&tx, signer, op);
    assert!(!tx.is_execution_deferred());
    assert_eq!(
        read_transaction::<Book>(&tx.world, "book", m.facility)?.as_ref(),
        Some(book)
    );
    assert_eq!(
        read_transaction::<CivicStateV1>(&tx.world, "civic", m.facility)?.as_ref(),
        civic
    );
    let prepared = result?;
    let writes: BTreeMap<_, _> = prepared.writes.into_iter().collect();
    let next: Book = decode(&writes[&key("book", m.facility)])?;
    let updated: CivicStateV1 = decode(&writes[&key("civic", m.facility)])?;
    let receipt: CivicReceiptV1 = read_frame(prepared.receipt.civic.as_deref().unwrap())?;
    assert_eq!(next.civic_balance, updated.escrow_balance()?);
    assert_eq!(prepared.receipt.totals, next.totals);
    Ok((next, updated, receipt))
}

#[test]
fn civic_escrow_is_separate_and_requires_a_bounded_authorized_transaction() {
    use crate::{kura::Kura, query::store::LiveQueryStore, state::State};
    use iroha_data_model::block::BlockHeader;
    use norito::core::{DecodeLimits, with_decode_limits_scope};

    let state = State::new_for_testing(
        economic_world(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let (mut m, initial) = setup();
    m.root = *state.network_id_ref().as_bytes();
    let mut policy = initial.policy().clone();
    policy.escrow = m.custody();
    m.civic_policy = Some(frame(&policy).unwrap());
    let civic = CivicStateV1::new(policy).unwrap();
    let registrar = &civic.policy().registrar.account;
    let auditor = &civic.policy().auditor.account;
    let treasury = &civic.policy().investigation_treasury.account;
    let holder = officer(30);
    let payer = holder.account.clone();
    let row = AccreditationV1 {
        holder,
        subject: [31; 32],
        evidence: [32; 32],
        service_eligible: false,
        completed_services: 0,
        delegate: None,
        valid_through: m.expires,
    };
    let mut book = Book::new(&m).unwrap();
    administer(&mut book, &m.manager, ActionV1::FundAdministration).unwrap();
    let command =
        |prior, action: CivicActionV1| request(&m, prior, ActionV1::Civic(frame(&action).unwrap()));
    let register = command(book.revision, CivicActionV1::Accredit(row.clone()));
    let ActionV1::Civic(bytes) = &register.action else {
        unreachable!()
    };
    // A local decoder refusal for either the policy or the nested command
    // must reach the outer transaction, even though its protocol result is Pending.
    {
        let mut block = state.block(BlockHeader::new(
            iroha_primitives::nonzero!(14_u64),
            None,
            None,
            14_000,
            0,
        ));
        for is_policy in [true, false] {
            let mut tx = block.transaction();
            let narrow = DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 128);
            let result = with_decode_limits_scope(narrow, || {
                if is_policy {
                    request_frame::<CivicPolicyV1>(
                        &tx.world,
                        m.civic_policy.as_deref().unwrap(),
                        MAX_OPERATION_BYTES,
                    )
                    .map(drop)
                } else {
                    request_frame::<CivicActionV1>(&tx.world, bytes, MAX_CIVIC_COMMAND_BYTES)
                        .map(drop)
                }
            });
            assert_eq!(result, Err(R::Pending));
            assert!(
                tx.take_execution_deferral()
                    .unwrap()
                    .decode_refusal()
                    .is_some()
            );
            assert!(tx.is_execution_deferred());
        }
    }
    let mut malformed = bytes.clone();
    malformed.push(0);
    let bad = request(&m, book.revision, ActionV1::Civic(malformed));
    let oversized = request(
        &m,
        book.revision,
        ActionV1::Civic(vec![0; MAX_CIVIC_COMMAND_BYTES + 1]),
    );
    let stale = command(book.revision + 1, CivicActionV1::Accredit(row.clone()));
    for (signer, op, stored, reason) in [
        (registrar, &bad, Some(&civic), R::InvalidTerms),
        (registrar, &register, None, R::Unauthorized),
        (registrar, &stale, Some(&civic), R::Stale),
        (registrar, &oversized, Some(&civic), R::Limit),
        (&payer, &register, Some(&civic), R::Unauthorized),
    ] {
        assert_eq!(
            prepare_civic(&state, &book, stored, 14, signer, op),
            Err(reason)
        );
    }
    assert_eq!(book.civic_balance, 0);
    let (pending_book, pending, _) =
        prepare_civic(&state, &book, Some(&civic), 14, registrar, &register).unwrap();
    let accept = command(pending_book.revision, CivicActionV1::Accept(row.clone()));
    let (accepted_book, accepted, _) =
        prepare_civic(&state, &pending_book, Some(&pending), 14, &payer, &accept).unwrap();
    let confirm = command(accepted_book.revision, CivicActionV1::Confirm(row));
    let (mut approved_book, approved, _) = prepare_civic(
        &state,
        &accepted_book,
        Some(&accepted),
        14,
        auditor,
        &confirm,
    )
    .unwrap();
    let cash = command(
        approved_book.revision,
        CivicActionV1::FundInvestigations(12),
    );
    assert_eq!(
        prepare_civic(&state, &approved_book, Some(&approved), 14, &payer, &cash),
        Err(R::Unauthorized)
    );
    let prior = approved_book.totals;
    approved_book.totals.custody = u64::MAX;
    assert_eq!(
        prepare_civic(&state, &approved_book, Some(&approved), 14, treasury, &cash),
        Err(R::Overflow)
    );
    assert_eq!(approved_book.civic_balance, 0);
    approved_book.totals = prior;
    let (mut funded, funded_row, receipt) =
        prepare_civic(&state, &approved_book, Some(&approved), 14, treasury, &cash).unwrap();
    assert_eq!(
        receipt.transfer,
        Some(CivicTransferV1 {
            from: treasury.clone(),
            to: m.custody(),
            amount: 12,
        })
    );
    assert_eq!(financial_totals(&funded), Ok(prior));
    assert_eq!(funded.civic_balance, 12);
    funded.totals.custody = u64::MAX - 1;
    let one = command(funded.revision, CivicActionV1::FundInvestigations(1));
    let (settled, _, _) =
        prepare_civic(&state, &funded, Some(&funded_row), 14, treasury, &one).unwrap();
    assert_eq!(settled.civic_balance, 13);
    assert_eq!(settled.totals.custody, u64::MAX);

    // Confirmation admits new risk. The applicant may still cancel the review
    // after suspension, termination, or expiry of the admission window.
    let cancel = command(
        accepted_book.revision,
        CivicActionV1::CancelReview(payer.clone()),
    );
    for (status, height) in [
        (EconomicActionV1::Suspend, 14),
        (EconomicActionV1::Terminate, 14),
        (EconomicActionV1::Grant, m.review + 1),
    ] {
        let mut inactive = accepted_book.clone();
        inactive.action = status;
        assert_eq!(
            prepare_civic(
                &state,
                &inactive,
                Some(&accepted),
                height,
                auditor,
                &confirm
            ),
            Err(R::Closed)
        );
        let (_, _, receipt) =
            prepare_civic(&state, &inactive, Some(&accepted), height, &payer, &cancel).unwrap();
        assert_eq!(receipt.height, height);
        assert!(receipt.transfer.is_none());
    }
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
            actor(45),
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
                hearing_funding: false,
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
        if height == after {
            assert_eq!(entry.cash, vec![Cash::Refund(treasury.clone(), 30)]);
            let mut redirected = entry.clone();
            redirected.cash = vec![Cash::Refund(entry.signer.clone(), 30)];
            assert_eq!(
                replay.verify(&block, &network, &m, &redirected, &receipt),
                Err(R::Evidence)
            );
        }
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
        Ok(vec![Cash::Refund(m.manager.clone(), 180)])
    );
    assert_eq!(exit.totals.custody, 0);
    assert!(!exit.administration_ready());
    assert_eq!(
        administer(&mut exit, &next.manager, FundAdministration),
        Ok(vec![Cash::Lock(180)])
    );
    assert_eq!(
        administer(&mut b, &next.manager, FundAdministration),
        Ok(vec![Cash::Lock(180), Cash::Refund(m.manager.clone(), 180)])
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
            hearing_funding: false,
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
        Ok(Cash::Refund(m.manager, 180))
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
                hearing_funding: false,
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
                hearing_funding: false,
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
    use super::state_execution::{at, dispatch, fixture};
    use crate::runtime::obligations::{Step, step};
    use MaterialKindV1 as Kind;
    use iroha_data_model::isi::InstructionBox;
    let (mut m, initial) = setup();
    use norito::{json, json::Value};
    let examples: Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/governance/parliament_civic_examples_v1.json"
    )))
    .unwrap();
    let example = &examples["I01_I17"];
    let given = |key: &str| example["given"][key].as_u64().unwrap();
    let mut policy = initial.policy().clone();
    m.review = given("filing_end");
    policy.filing_end = m.review;
    policy.appeal_blocks = given("appeal_blocks");
    policy.completion_blocks = given("completion_blocks");
    let cost = given("investigation_cost");
    policy.investigation_cost = cost;
    let hearing_height = given("hearing_height");
    assert_eq!(given("free_cash"), initial.escrow_balance().unwrap());
    policy.investigation_treasury = officer(15);
    m.civic_policy = Some(frame(&policy).unwrap());
    let (state, m) = fixture(m, Mintable::Not);
    let mut replay = Replay::new(&m, 9).unwrap();
    let run = |r: &mut Replay, signer: &AccountId, h, action| {
        let op = request(&m, r.book.revision, action);
        dispatch(&state, h, signer, &op).unwrap_or_else(|e| panic!("refused at height {h}: {e:?}"));
        let view = state.view();
        let world = view.world();
        let result = receipt(world, op.operation).unwrap().unwrap();
        let entry: Entry = decode(
            world
                .economic_records()
                .get(&entry_key(m.facility, r.book.entries + 1))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(entry.request, op);
        assert_eq!(&entry.signer, signer);
        r.verify(world, state.network_id_ref(), &m, &entry, &result)
            .unwrap();
        assert_eq!(r.civic, civic_observation(world, m.facility).unwrap());
        assert_eq!(
            Some(&r.book),
            read::<Book>(world, "book", m.facility).unwrap().as_ref()
        );
        entry.cash
    };
    run(&mut replay, &m.manager, 14, ActionV1::FundAdministration);
    let command = |a: &CivicActionV1| ActionV1::Civic(frame(a).unwrap());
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
    for i in (10..=14).chain([16]) {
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
        (15, end + 4, CivicActionV1::FundInvestigations(cost)),
        (24, hearing_height, endorse.clone()),
    ]);
    for (who, h, action) in actions {
        if h == end + 4 {
            let failed = request(&m, replay.book.revision, command(&endorse));
            assert_eq!(
                dispatch(&state, h - 1, &actor(24), &failed),
                Err(refusal(R::Capacity))
            );
            for (amount, expected) in [(0, None), (cost, Some(Step::Complete)), (cost + 1, None)] {
                let op = request(
                    &m,
                    replay.book.revision,
                    command(&CivicActionV1::FundInvestigations(amount)),
                );
                let input: InstructionBox = ExecuteEconomicOperationV1::new(&op).unwrap().into();
                {
                    let mut block = at(&state, h);
                    let tx = block.transaction();
                    assert_eq!(step(&input, &tx.world), expected);
                }
                if expected.is_none() {
                    assert_eq!(
                        dispatch(&state, h, &actor(15), &op),
                        Err(refusal(R::Closed))
                    );
                } else {
                    assert_eq!(
                        dispatch(&state, h, &actor(16), &op),
                        Err(refusal(R::Unauthorized))
                    );
                }
            }
        }
        let cash = run(&mut replay, &actor(who), h, command(&action));
        if h == end + 4 {
            assert_eq!(cash, vec![Cash::Lock(cost)]);
        }
    }
    let status = |r: &Replay| {
        r.civic
            .as_ref()
            .unwrap()
            .petition_status(case)
            .unwrap()
            .clone()
    };
    let hearing = status(&replay);
    assert_eq!(hearing.phase, PetitionPhaseV1::Hearing);
    let deposit = replay.book.civic_balance;
    let by = hearing.hearing_by.unwrap();
    // An alternative history with no publications must release the reserve
    // and refund the original treasury. The trigger owns no part of it.
    let mut abandoned = replay.civic.clone().unwrap();
    let lapsed = abandoned
        .apply(&actor(16), by + 1, petition(PetitionStepV1::Lapse))
        .unwrap();
    assert_eq!(lapsed.petition.unwrap().phase, PetitionPhaseV1::Lapsed);
    let refund = abandoned
        .apply(&actor(16), by + 1, CivicActionV1::ReturnInvestigationFunds)
        .unwrap()
        .transfer
        .unwrap();
    assert_eq!(refund.to, actor(15));
    assert!(!abandoned.outstanding_obligations());
    let excess = request(
        &m,
        replay.book.revision,
        command(&CivicActionV1::FundInvestigations(1)),
    );
    assert_eq!(
        dispatch(&state, hearing_height + 1, &actor(15), &excess),
        Err(refusal(R::Closed))
    );
    for (who, kind, id) in [
        (11, Kind::Proposal, 1),
        (16, Kind::Competing, 2),
        (12, Kind::NoAction, 3),
        (14, Kind::Investigation, 4),
        (11, Kind::Translation([1; 32]), 5),
    ] {
        let publish = petition(PetitionStepV1::Publish(PublicationV1 {
            kind,
            content: [id; 32],
        }));
        run(
            &mut replay,
            &actor(who),
            hearing_height + 1,
            command(&publish),
        );
    }
    let root = status(&replay).record;
    run(
        &mut replay,
        &actor(21),
        hearing_height + 2,
        command(&petition(PetitionStepV1::AttestAvailable(root))),
    );
    // A third party cannot reclassify income as a capital refund by
    // waiting for expiry. The rejected transaction leaves the exact payable
    // in escrow, including its availability record and administration.
    let lapse = command(&petition(PetitionStepV1::Lapse));
    let op = request(&m, replay.book.revision, lapse.clone());
    state_execution::limit_holding(&state, by + 1, &m, 14, Some(50));
    assert!(dispatch(&state, by + 1, &actor(16), &op).is_err());
    {
        let view = state.view();
        assert!(receipt(view.world(), op.operation).unwrap().is_none());
        assert_eq!(
            replay.civic,
            civic_observation(view.world(), m.facility).unwrap()
        );
        assert_eq!(
            Some(&replay.book),
            read::<Book>(view.world(), "book", m.facility)
                .unwrap()
                .as_ref()
        );
    }
    state_execution::limit_holding(&state, by + 2, &m, 14, None);
    let cash = run(&mut replay, &actor(16), by + 2, lapse);
    let [Cash::Pay(attestor, paid)] = cash.as_slice() else {
        panic!("missing investigation pay");
    };
    assert_eq!(attestor, &actor(14));
    assert_eq!(
        json!({
            "appeal_until": (hearing.appeal_until),
            "review_by": (hearing.review_by),
            "hearing_by": by,
            "earliest_lapse": (lapsed.height),
            "treasury_deposit": deposit,
            "unattested_refund": (refund.amount),
            "attested_payment": (*paid),
            "remaining": (replay.book.civic_balance)
        }),
        example["expect"]
    );
    assert_eq!(status(&replay).phase, PetitionPhaseV1::Closed);
    assert_eq!(replay.book.civic_balance, 0);
    run(
        &mut replay,
        &actor(16),
        m.expires + 1,
        ActionV1::CloseAdministration,
    );
    assert_eq!(replay.book.totals.custody, 0);
    let mut block = at(&state, m.expires + 2);
    assert!(!has_live(&block.transaction().world));
}
