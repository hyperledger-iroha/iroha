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
    let title = key("title", loan.c.title);
    let owner = (op.facility, op.business);
    if encumbered(before) && load::<(Id, Id)>(world, &title)? != Some(owner) {
        return Err(R::Evidence.into());
    }
    if matches!(op.action, ActionV1::Reserve) {
        if world.economic_records().get(&title).is_some() {
            return Err(R::Conflict.into());
        }
        changes.put(title, &owner)?;
    }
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
