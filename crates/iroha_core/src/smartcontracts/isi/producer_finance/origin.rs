//! Attribute only order movements to their immutable terms. Facility-level
//! authority, administration and civic balances never become loan proceeds.
use super::*;
use reads::MandateSummaryV1;

fn bound(row: &MandateSummaryV1, m: &MandateV1, id: Id) -> Result<()> {
    if row.mandate != id
        || row.facility != m.facility
        || row.sequence != m.sequence
        || row.currency != m.currency
        || row.funding != m.funding
        || row.predecessor != m.predecessor
    {
        return Err(R::Evidence);
    }
    row.validate()
}

/// Order balances and application outcomes for the requested mandate.
/// Reads the exact index even if these orders now have a different servicer.
///
/// # Errors
/// Refuses missing, orphaned, incorrectly bound or inconsistent records.
pub fn mandate_summary(world: &impl WorldReadOnly, id: Id) -> Result<Option<MandateSummaryV1>> {
    match (mandate(world, id)?, read(world, "origin", id)?) {
        (None, None) => Ok(None),
        (Some(m), Some(row)) if m.id()? == id => {
            bound(&row, &m, id)?;
            Ok(Some(row))
        }
        _ => Err(R::Evidence),
    }
}

// Compare two states of a single facility immediately around one order.
// Withdrawals are checked against this mandate's own balance even when the
// facility as a whole has ample cash. No signed intermediate is needed.
fn movement(balance: u64, before: u64, after: u64) -> Result<u64> {
    if after >= before {
        add(balance, after - before)
    } else {
        balance.checked_sub(before - after).ok_or(R::Evidence)
    }
}

pub(super) fn post(
    previous: &MandateSummaryV1,
    m: &MandateV1,
    op: &OperationV1,
    order: &Loan,
    before: TotalsV1,
    after: TotalsV1,
) -> Result<MandateSummaryV1> {
    bound(previous, m, op.mandate)?;
    if order.c.mandate != op.mandate
        || order.c.order != op.business
        || op.facility != m.facility
        || op.business == m.facility
        || before.administration != after.administration
    {
        return Err(R::Evidence);
    }
    let mut row = previous.clone();
    // Spell out every member so adding an account requires a decision about
    // which institution owns it.
    let t = previous.totals;
    row.totals = TotalsV1 {
        issued: movement(t.issued, before.issued, after.issued)?,
        retired: movement(t.retired, before.retired, after.retired)?,
        reserved_issue: movement(
            t.reserved_issue,
            before.reserved_issue,
            after.reserved_issue,
        )?,
        outstanding: movement(t.outstanding, before.outstanding, after.outstanding)?,
        undrawn: movement(t.undrawn, before.undrawn, after.undrawn)?,
        released: movement(t.released, before.released, after.released)?,
        at_risk: movement(t.at_risk, before.at_risk, after.at_risk)?,
        realized: movement(t.realized, before.realized, after.realized)?,
        recovered: movement(t.recovered, before.recovered, after.recovered)?,
        returned: movement(t.returned, before.returned, after.returned)?,
        fees: movement(t.fees, before.fees, after.fees)?,
        // A blocked payment leaves the order and becomes a segregated
        // facility debt. Later collection cannot debit this origin again.
        custody: movement(
            t.custody,
            sub(before.custody, before.reserved_payouts)?,
            sub(after.custody, after.reserved_payouts)?,
        )?,
        junior_undrawn: movement(
            t.junior_undrawn,
            before.junior_undrawn,
            after.junior_undrawn,
        )?,
        junior_released: movement(
            t.junior_released,
            before.junior_released,
            after.junior_released,
        )?,
        junior_lost: movement(t.junior_lost, before.junior_lost, after.junior_lost)?,
        junior_recovered: movement(
            t.junior_recovered,
            before.junior_recovered,
            after.junior_recovered,
        )?,
        administration: 0,
        reserved_payouts: 0,
    };
    order.record_outcome(&op.action, &mut row.outcomes)?;
    row.validate()?;
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribution_checks_the_original_balance_before_borrowing_from_another_mandate() {
        assert_eq!(movement(0, 1000, 999), Err(R::Evidence));
        assert_eq!(movement(5, 1000, 995), Ok(0));
        assert_eq!(movement(5, 1000, 1003), Ok(8));
        assert_eq!(movement(u64::MAX, u64::MAX, u64::MAX), Ok(u64::MAX));
        assert_eq!(movement(u64::MAX, 0, 1), Err(R::Overflow));
    }
}
