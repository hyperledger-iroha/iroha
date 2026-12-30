//! Plan one facility operation against the authenticated, immutable parent rows.

use super::*;

pub(super) struct Prepared {
    pub(super) book: Book,
    pub(super) legs: Vec<Cash>,
    stage: StageV1,
    revision: u64,
    civic: Option<Vec<u8>>,
}

impl Prepared {
    pub(super) fn receipt(&self, op: &OperationV1, request: Id, height: u64) -> FacilityReceiptV1 {
        FacilityReceiptV1 {
            request,
            facility: op.facility,
            mandate: op.mandate,
            business: op.business,
            operation: op.operation,
            height,
            revision: self.revision,
            stage: self.stage,
            totals: self.book.totals,
            civic: self.civic.clone(),
        }
    }
}

/// Proposing a mandate neither opens a facility nor consumes its next revision.
pub(super) fn proposal_receipt(
    op: &OperationV1,
    terms: &MandateV1,
    current: Option<&Book>,
    request: Id,
    height: u64,
) -> Result<FacilityReceiptV1> {
    // A servicing operation advances the book revision but never the mandate sequence.
    let (prior, sequence, previous, totals) = match current {
        Some(book) => (
            book.revision,
            book.terms.sequence,
            Some(book.terms.id()?),
            book.totals,
        ),
        None => (0, 0, None, TotalsV1::default()),
    };
    if op.business != op.facility
        || terms.facility != op.facility
        || terms.id()? != op.mandate
        || terms.sequence != add(sequence, 1)?
        || terms.predecessor != previous
        || op.prior != prior
    {
        return Err(R::Stale);
    }
    Ok(FacilityReceiptV1 {
        request,
        facility: op.facility,
        mandate: op.mandate,
        business: op.business,
        operation: op.operation,
        height,
        revision: prior,
        stage: StageV1::Facility,
        totals,
        civic: None,
    })
}

pub(super) fn prepare(
    state: &StateTransaction<'_, '_>,
    signer: &AccountId,
    op: &OperationV1,
    height: u64,
    changes: &mut Changes,
) -> Attempt<Prepared> {
    let mut book = records::current(&*state.world, op.facility)?.ok_or(R::Pending)?;
    if &book.terms.root != state.network_id().as_bytes() {
        return Err(R::Unauthorized.into());
    }
    let mut legs = Vec::new();
    let mut civic = None;
    let (stage, revision) = if op.business == op.facility {
        if op.mandate != book.terms.id()? || op.prior != book.revision {
            return Err(R::Stale.into());
        }
        match &op.action {
            ActionV1::FundAdministration => fund(&mut book, signer, height, &mut legs)?,
            ActionV1::Observe(observation) => {
                require(signer, &book.terms.publisher)?;
                book.observe(*observation, height)?;
            }
            ActionV1::Civic(bytes) => {
                let name = key("civic", op.facility);
                let previous = load::<CivicStateV1>(&*state.world, &name)?;
                let opening = book.civic_balance;
                let (next, result) =
                    civic::apply(state, &mut book, signer, height, bytes, previous)?;
                civic_leg(&book, signer, opening, result.transfer.as_ref(), &mut legs)?;
                civic = Some(frame(&result)?);
                changes.put(name, &next)?;
            }
            _ => return Err(R::InvalidTerms.into()),
        }
        (StageV1::Facility, add(book.revision, 1)?)
    } else {
        let loan = order(
            &*state.world,
            &mut book,
            signer,
            op,
            height,
            &mut legs,
            changes,
        )?;
        changes.put(key("order", op.business), &loan)?;
        (loan.stage, loan.revision)
    };
    account(&mut book, &legs)?;
    book.revision = add(book.revision, 1)?;
    book.validate()?;
    changes.put(key("book", op.facility), &book)?;
    Ok(Prepared {
        book,
        legs,
        stage,
        revision,
        civic,
    })
}

fn fund(book: &mut Book, signer: &AccountId, height: u64, legs: &mut Vec<Cash>) -> Result<()> {
    require(signer, &book.terms.manager)?;
    if !book.admits(height) {
        return Err(R::Closed);
    }
    if book.administrator.is_some() {
        return Err(R::Duplicate);
    }
    let amount = book.terms.limits.administration;
    book.administrator = Some(signer.clone());
    book.totals.administration = amount;
    legs.push(Cash::Lock(amount));
    Ok(())
}

/// The civic reducer may collect from the actual signer or release its own escrow.
/// Neither the administration reserve nor an order subscription can pay a civic debt.
fn civic_leg(
    book: &Book,
    signer: &AccountId,
    opening: u64,
    movement: Option<&iroha_data_model::governance::economics::civic::CivicTransferV1>,
    legs: &mut Vec<Cash>,
) -> Result<()> {
    let custody = book.terms.custody();
    let Some(transfer) = movement else {
        return if opening == book.civic_balance {
            Ok(())
        } else {
            Err(R::Evidence)
        };
    };
    let n = transfer.amount;
    if n == 0 {
        return Err(R::InvalidTerms);
    }
    if &transfer.from == signer && transfer.to == custody && add(opening, n)? == book.civic_balance
    {
        legs.push(Cash::Lock(n));
    } else if transfer.from == custody
        && transfer.to.class() != AccountClass::Protocol
        && sub(opening, n)? == book.civic_balance
    {
        legs.push(Cash::Pay(transfer.to.clone(), n));
    } else {
        return Err(R::Unauthorized);
    }
    Ok(())
}

fn account(book: &mut Book, legs: &[Cash]) -> Result<()> {
    let mut balance = book.totals.custody;
    for leg in legs {
        balance = match leg {
            Cash::Lock(n) => add(balance, *n)?,
            Cash::Pay(_, n) | Cash::Retire(n) => sub(balance, *n)?,
            Cash::Issue(_, _) => balance,
        };
    }
    if balance < add(book.totals.administration, book.civic_balance)? {
        return Err(R::Limit);
    }
    book.totals.custody = balance;
    Ok(())
}

fn encumbered(stage: StageV1) -> bool {
    matches!(
        stage,
        StageV1::Reserved
            | StageV1::Working
            | StageV1::Current
            | StageV1::Workout
            | StageV1::Impaired
    )
}

/// The global root binds each authoritative partial claim to one immutable order.
/// A title can secure a subsequent order after closure. A claim cannot be replayed
/// under a different title, facility or mandate, even after the loan is repaid.
fn check_entitlements(
    world: &impl WorldReadOnly,
    loan: &Loan,
    facility: Id,
    action: &ActionV1,
    changes: &mut Changes,
) -> Attempt<()> {
    let c = &loan.c;
    let owner = (facility, c.order);
    // CommitmentV1 bounds each schedule to sixteen distinct partial claims.
    let keys = std::iter::once(key("title", c.title))
        .chain(c.schedule.iter().map(|claim| key("claim", claim.id)));
    if encumbered(loan.stage) {
        for name in keys {
            if load::<(Id, Id)>(world, &name)? != Some(owner) {
                return Err(R::Evidence.into());
            }
        }
    } else if matches!(action, ActionV1::Subscribe | ActionV1::Reserve) {
        // Check before locking a subscription, then recheck at reservation.
        // Two providers may subscribe before either manager acts.
        if keys
            .clone()
            .any(|name| world.economic_records().get(&name).is_some())
        {
            return Err(R::Conflict.into());
        }
        if matches!(action, ActionV1::Reserve) {
            for name in keys {
                changes.put(name, &owner)?;
            }
        }
    }
    Ok(())
}

fn order(
    world: &impl WorldReadOnly,
    book: &mut Book,
    signer: &AccountId,
    op: &OperationV1,
    height: u64,
    legs: &mut Vec<Cash>,
    changes: &mut Changes,
) -> Attempt<Loan> {
    let existing = load::<Loan>(world, &key("order", op.business))?;
    if let ActionV1::Apply(terms) = &op.action {
        if existing.is_some() {
            return Err(R::Duplicate.into());
        }
        if op.prior != 0
            || terms.order != op.business
            || terms.mandate != op.mandate
            || op.mandate != book.terms.id()?
        {
            return Err(R::Stale.into());
        }
        if !book.admits(height) || book.administrator.is_none() {
            return Err(R::Closed.into());
        }
        let mut loan = Loan::open(terms.clone(), &book.terms, signer, height)?;
        loan.revision = 1;
        loan.validate(&book.terms)?;
        book.live = add(book.live, 1)?;
        return Ok(loan);
    }
    let mut loan = existing.ok_or(R::Pending)?;
    if loan.c.order != op.business || loan.c.mandate != op.mandate || loan.revision != op.prior {
        return Err(R::Stale.into());
    }
    let (terms, _) = records::retained(world, op.mandate, book.terms.facility)?;
    if terms.root != book.terms.root
        || terms.currency != book.terms.currency
        || terms.funding != book.terms.funding
    {
        return Err(R::Conflict.into());
    }
    loan.validate(&terms)?;
    let before = loan.stage;
    check_entitlements(world, &loan, op.facility, &op.action, changes)?;
    loan.step(book, &terms, signer, op, height, legs)?;
    if loan.stage == StageV1::Closed {
        if encumbered(before) {
            changes.release(loan.c.title)?;
        }
        book.live = sub(book.live, 1)?;
    }
    loan.revision = add(loan.revision, 1)?;
    Ok(loan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::governance::economics::civic::CivicTransferV1;

    #[test]
    fn a_partial_claim_cannot_back_two_orders_even_under_different_titles() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::block::BlockHeader;

        let state = State::new(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(
            iroha_primitives::nonzero!(1_u64),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        let m = sample_mandate();
        let c = super::super::tests::order(&m);
        let mut first = Loan::open(c.clone(), &m, &c.producer, 10).unwrap();
        first.stage = StageV1::Selected;
        let mut second = first.clone();
        second.c.order = [130; 32];
        second.c.title = [131; 32];
        second.c.schedule[0].id = [132; 32];
        let shared = key("claim", c.schedule[1].id);
        let mut subscription = Changes::default();
        for loan in [&first, &second] {
            check_entitlements(
                &*tx.world,
                loan,
                m.facility,
                &ActionV1::Subscribe,
                &mut subscription,
            )
            .unwrap();
        }
        subscription.publish(&mut tx.world);
        assert!(tx.world.economic_records.is_empty());
        let mut accepted = Changes::default();
        check_entitlements(
            &*tx.world,
            &first,
            m.facility,
            &ActionV1::Reserve,
            &mut accepted,
        )
        .unwrap();
        assert!(tx.world.economic_records.is_empty());
        accepted.publish(&mut tx.world);
        first.stage = StageV1::Reserved;
        check_entitlements(
            &*tx.world,
            &first,
            m.facility,
            &ActionV1::Start,
            &mut Changes::default(),
        )
        .unwrap();
        assert!(matches!(
            check_entitlements(
                &*tx.world,
                &first,
                [133; 32],
                &ActionV1::Start,
                &mut Changes::default()
            ),
            Err(ExecutionAttemptError::Rejected(R::Evidence))
        ));
        for action in [ActionV1::Subscribe, ActionV1::Reserve] {
            let mut refused = Changes::default();
            assert!(matches!(
                check_entitlements(&*tx.world, &second, m.facility, &action, &mut refused),
                Err(ExecutionAttemptError::Rejected(R::Conflict))
            ));
            refused.publish(&mut tx.world);
            assert!(
                tx.world
                    .economic_records
                    .get(&key("title", second.c.title))
                    .is_none()
            );
            assert!(
                tx.world
                    .economic_records
                    .get(&key("claim", second.c.schedule[0].id))
                    .is_none()
            );
        }
        let mut closing = Changes::default();
        closing.release(c.title).unwrap();
        closing.publish(&mut tx.world);
        assert_eq!(
            load::<(Id, Id)>(&*tx.world, &shared).unwrap(),
            Some((m.facility, c.order))
        );
        assert!(matches!(
            check_entitlements(
                &*tx.world,
                &second,
                [133; 32],
                &ActionV1::Reserve,
                &mut Changes::default()
            ),
            Err(ExecutionAttemptError::Rejected(R::Conflict))
        ));
        second.c.title = c.title;
        second.c.schedule[1].id = [134; 32];
        check_entitlements(
            &*tx.world,
            &second,
            m.facility,
            &ActionV1::Reserve,
            &mut Changes::default(),
        )
        .unwrap();
    }

    #[test]
    fn funding_reserves_cannot_cover_disbursements_or_another_administration() {
        let m = sample_mandate();
        let mut b = Book::new(&m).unwrap();
        let mut legs = Vec::new();
        assert_eq!(
            fund(&mut b, &m.custodian, m.starts, &mut legs),
            Err(R::Unauthorized)
        );
        assert_eq!(
            fund(&mut b, &m.manager, m.starts - 1, &mut legs),
            Err(R::Closed)
        );
        assert!(legs.is_empty());
        fund(&mut b, &m.manager, m.starts, &mut legs).unwrap();
        assert_eq!(
            fund(&mut b, &m.manager, m.starts, &mut legs),
            Err(R::Duplicate)
        );
        assert_eq!(legs, vec![Cash::Lock(m.limits.administration)]);
        account(&mut b, &legs).unwrap();
        assert_eq!(
            account(&mut b, &[Cash::Pay(m.manager.clone(), 1)]),
            Err(R::Limit)
        );
        assert_eq!(account(&mut b, &[Cash::Retire(1)]), Err(R::Limit));
        assert_eq!(account(&mut b, &[Cash::Lock(u64::MAX)]), Err(R::Overflow));
        assert_eq!(b.totals.custody, m.limits.administration);
        b.validate().unwrap();
    }

    #[test]
    fn civic_receipt_spends_only_its_own_prefunded_balance() {
        let m = sample_mandate();
        let mut b = Book::new(&m).unwrap();
        let mut legs = Vec::new();
        let mut movement = CivicTransferV1 {
            from: m.manager.clone(),
            to: m.custody(),
            amount: 20,
        };
        b.civic_balance = 20;
        assert_eq!(
            civic_leg(&b, &m.auditor, 0, Some(&movement), &mut legs),
            Err(R::Unauthorized)
        );
        assert_eq!(
            civic_leg(&b, &m.manager, 0, None, &mut legs),
            Err(R::Evidence)
        );
        assert!(legs.is_empty());
        civic_leg(&b, &m.manager, 0, Some(&movement), &mut legs).unwrap();
        account(&mut b, &legs).unwrap();
        assert_eq!(b.totals.custody, 20);
        legs.clear();
        b.civic_balance = 0;
        std::mem::swap(&mut movement.from, &mut movement.to);
        civic_leg(&b, &m.auditor, 20, Some(&movement), &mut legs).unwrap();
        assert_eq!(legs, vec![Cash::Pay(m.manager, 20)]);
        account(&mut b, &legs).unwrap();
        assert_eq!(b.totals.custody, 0);
        assert!(encumbered(StageV1::Reserved));
        assert!(encumbered(StageV1::Impaired));
        assert!(!encumbered(StageV1::Closed));
    }
}
