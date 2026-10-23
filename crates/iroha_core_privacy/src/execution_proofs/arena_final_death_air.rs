//! Final-tick death, exact account limbs and FFA completion for the bounded slice.
//!
//! Every death follows the constrained ordered contacts. Two fixed FFA slots
//! leave no third-party assist or teammate recipient. This is research coverage,
//! not admission, authenticated Core history, a complete World or settlement.
use super::*;

const RADIX: i64 = 1_i64 << 32;
type Accounts = [[u32; 9]; 2];
type Limbs = [Value; 2];

#[derive(Clone)]
pub(super) struct DeathClaim {
    pub(super) lethal: [i64; 2],
    pub(super) killer: [i64; 2],
    // Canonical victim-slot order, including an unchanged stage for no death.
    pub(super) accounts: [Accounts; 2],
    // FFA's sole eligible recipient is 1-victim; zero means no allocation.
    pub(super) awards: [[u32; 2]; 2],
}

fn limbs_zero(air: &mut IntegerAirV1, a: Limbs) -> Value {
    let low = zero(air, a[0]);
    let high = zero(air, a[1]);
    air.and(low, high)
}
fn limbs_less(air: &mut IntegerAirV1, a: Limbs, b: Limbs) -> Value {
    let high_less = air.less(a[1], b[1]);
    let high_delta = air.sub(a[1], b[1]);
    let same_high = zero(air, high_delta);
    let low_less = air.less(a[0], b[0]);
    let tied_low = air.and(same_high, low_less);
    air.or(high_less, tied_low)
}
fn limbs_add(air: &mut IntegerAirV1, a: Limbs, b: Limbs) -> Limbs {
    let low = air.add(a[0], b[0]);
    let (carry, low) = air.divmod_unsigned(low, RADIX);
    let high = air.add(a[1], b[1]);
    [low, air.add(high, carry)]
}
fn limbs_sub(air: &mut IntegerAirV1, a: Limbs, b: Limbs) -> Limbs {
    let borrow = air.less(a[0], b[0]);
    let low = air.sub(a[0], b[0]);
    let borrowed = air.mul_constant(borrow, RADIX);
    let low = air.add(low, borrowed);
    let high = air.sub(a[1], b[1]);
    [low, air.sub(high, borrow)]
}
fn tranche(air: &mut IntegerAirV1, initial: Limbs) -> Limbs {
    // Long division: each intermediate stays below 10*2^32. No full u64 is
    // represented in one Goldilocks element or signed host integer.
    let (high, remainder) = air.divmod_unsigned(initial[1], 10);
    let carry = air.mul_constant(remainder, RADIX);
    let low = air.add(carry, initial[0]);
    let (low, _) = air.divmod_unsigned(low, 10);
    [low, high]
}
fn input_accounts(row: &mut Row, accounts: Accounts) -> Result<[[Value; 9]; 2]> {
    let mut out = [[Value::constant(0); 9]; 2];
    for slot in 0..2 {
        for field in 0..9 {
            out[slot][field] = row.input(i64::from(accounts[slot][field]), 0, U32_MAX)?;
        }
    }
    Ok(out)
}
fn conserved(row: &mut Row, accounts: [[Value; 9]; 2]) {
    let initial = limbs_add(
        &mut row.air,
        [accounts[0][0], accounts[0][1]],
        [accounts[1][0], accounts[1][1]],
    );
    let mut total = [Value::constant(0); 2];
    for account in accounts {
        total = limbs_add(&mut row.air, total, [account[2], account[3]]);
        total = limbs_add(&mut row.air, total, [account[4], account[5]]);
        let excess = limbs_less(
            &mut row.air,
            [account[0], account[1]],
            [account[2], account[3]],
        );
        row.air.equate(excess, Value::constant(0));
        let paid = row.air.less(account[8], Value::constant(11));
        row.air.equate(paid, Value::constant(1));
    }
    // The high accumulator deliberately retains its carry above 32 bits;
    // these two limbs encode the complete up-to-66-bit sum without wrapping.
    row.air.equate(initial[0], total[0]);
    row.air.equate(initial[1], total[1]);
}
pub(super) fn account_step(
    before: Accounts,
    victim: usize,
    lethal: i64,
) -> Result<(Row, [[Value; 9]; 2], Limbs)> {
    let mut row = Row::new();
    let mut next = input_accounts(&mut row, before)?;
    let dead = row.input(lethal, 0, 1)?;
    let killer = 1 - victim;
    next[victim][7] = row.air.add(next[victim][7], dead);
    next[killer][6] = row.air.add(next[killer][6], dead);
    let amount = tranche(&mut row.air, [next[victim][0], next[victim][1]]);
    let no_tranche = limbs_zero(&mut row.air, amount);
    let nonzero = row.air.not(no_tranche);
    let paid = row.air.and(dead, nonzero);
    let insufficient = limbs_less(&mut row.air, [next[victim][2], next[victim][3]], amount);
    let invalid = row.air.and(paid, insufficient);
    row.air.equate(invalid, Value::constant(0));
    let paid_ten = row.air.less(Value::constant(9), next[victim][8]);
    let invalid = row.air.and(paid, paid_ten);
    row.air.equate(invalid, Value::constant(0));
    let amount = amount.map(|part| row.air.select(dead, part, Value::constant(0)));
    let reserve = limbs_sub(&mut row.air, [next[victim][2], next[victim][3]], amount);
    next[victim][2..4].copy_from_slice(&reserve);
    next[victim][8] = row.air.add(next[victim][8], paid);
    let earnings = limbs_add(&mut row.air, [next[killer][4], next[killer][5]], amount);
    next[killer][4..6].copy_from_slice(&earnings);
    Ok((row, next, amount))
}

pub(super) fn complete(
    prepared: &Boundary,
    contacts: [[i64; P]; 2],
    history: &[[u32; 4]],
    claim: &DeathClaim,
    after: &Boundary,
    rows: &mut Vec<Row>,
) -> Result<()> {
    let mut current_accounts = prepared.accounts;
    for victim in 0..2 {
        let mut row = Row::new();
        let health = row.input(contacts[victim][HP], 0, 150)?;
        let dead = zero(&mut row.air, health);
        row.output(dead, claim.lethal[victim], 0, 1)?;
        let killer = row.air.select(
            dead,
            Value::constant((1 - victim) as i64),
            Value::constant(255),
        );
        row.output(killer, claim.killer[victim], 0, 255)?;
        for field in 0..P {
            let (lo, hi) = if field == HP || field == ALIVE {
                (0, PLAYER_BOUNDS[field].1)
            } else {
                PLAYER_BOUNDS[field]
            };
            let value = row.input(contacts[victim][field], lo, hi)?;
            let replacement = match field {
                ALIVE | CHARGE | RELOAD | STANCE | MARK => Some(0),
                RESPAWN => Some(480),
                CHARGE_WEAPON => Some(255),
                _ => None,
            };
            let value =
                replacement.map_or(value, |n| row.air.select(dead, Value::constant(n), value));
            row.output(value, after.players[victim][field], lo, hi)?;
        }
        rows.push(row);
        let (mut row, next, amount) = account_step(current_accounts, victim, claim.lethal[victim])?;
        for slot in 0..2 {
            for field in 0..9 {
                // Exact u32 output bounds reject counter/earnings overflow and
                // reserve underflow instead of wrapping or saturating.
                row.output(
                    next[slot][field],
                    i64::from(claim.accounts[victim][slot][field]),
                    0,
                    U32_MAX,
                )?;
            }
        }
        for part in 0..2 {
            row.output(
                amount[part],
                i64::from(claim.awards[victim][part]),
                0,
                U32_MAX,
            )?;
        }
        rows.push(row);
        current_accounts = claim.accounts[victim];
    }
    for slot in 0..2 {
        eq_slice(
            rows,
            &current_accounts[slot].map(i64::from),
            &after.accounts[slot].map(i64::from),
        )?;
    }
    // Stable retain by victim, not by attacker; older and newly appended
    // damage against a surviving victim must remain in their original order.
    let retained = history
        .iter()
        .filter(|h| claim.lethal[h[2] as usize] == 0)
        .collect::<Vec<_>>();
    if retained.len() != after.history.len() || history.len() > HISTORY_CAP {
        return Err("death history capacity or retained count mismatch");
    }
    for (expected, actual) in retained.into_iter().zip(&after.history) {
        eq_slice(rows, &expected.map(i64::from), &actual.map(i64::from))?;
    }
    let mut row = Row::new();
    let accounts = input_accounts(&mut row, after.accounts)?;
    conserved(&mut row, accounts);
    let exhausted = accounts.map(|a| {
        let no_initial = limbs_zero(&mut row.air, [a[0], a[1]]);
        let initial = row.air.not(no_initial);
        let empty = limbs_zero(&mut row.air, [a[2], a[3]]);
        row.air.and(initial, empty)
    });
    let exhausted = row.air.or(exhausted[0], exhausted[1]);
    let offline = row.input(prepared.globals[5], 0, 1)?;
    let online = row.air.not(offline);
    let exhaustion_end = row.air.and(online, exhausted);
    let now = row.input(prepared.globals[TICK], 0, 35999)?;
    let next = row.air.add_constant(now, 1);
    let maximum = row.input(prepared.globals[2], 2, 36000)?;
    let delta = row.air.sub(next, maximum);
    let clock_end = zero(&mut row.air, delta);
    let terminal = row.air.or(exhaustion_end, clock_end);
    row.output(terminal, after.globals[10], 0, 1)?;
    let kills_delta = row.air.sub(accounts[0][6], accounts[1][6]);
    let tied_kills = zero(&mut row.air, kills_delta);
    let winners = std::array::from_fn::<_, 2, _>(|slot| {
        let other = 1 - slot;
        let more = row.air.less(accounts[other][6], accounts[slot][6]);
        let fewer = row.air.less(accounts[slot][7], accounts[other][7]);
        let tiebreak = row.air.and(tied_kills, fewer);
        row.air.or(more, tiebreak)
    });
    let unique = row.air.or(winners[0], winners[1]);
    let tag = row
        .air
        .select(unique, Value::constant(2), Value::constant(3));
    let tag = row.air.select(terminal, tag, Value::constant(0));
    let value = row.air.and(terminal, winners[1]);
    row.output(tag, after.globals[19], 0, 3)?;
    row.output(value, after.globals[20], 0, 1)?;
    rows.push(row);
    Ok(())
}

#[cfg(test)]
#[path = "arena_final_death_air_tests.rs"]
pub(super) mod tests;
