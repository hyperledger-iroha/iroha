//! The part of the page of operation 2 about stake that the cut pays back.
//!
//! The conversion decides nothing of this: `native/stakes/settle.rs` applies one rule to the old
//! State. This seat repeats that step on its own old State, and the page shows the result, so the
//! four validators read the rule before they sign. The signature covers the converted State, which
//! holds the result. No signed object names the rows again.
use super::{
    Result,
    lists::{List, Part, Row},
};
use crate::migration::convert;
use iroha_primitives::numeric::Quantity;
use std::str::FromStr;

/// WORKING CHOICE for owner question 56 (ruling 52), in the words of the part `stakes`.
pub(super) const STAKES: Part = Part {
    title: "Stake of other accounts",
    rule: &[
        "  At the cut, stake that an account other than the validator holds with a validator,",
        "  bonded or waiting for withdrawal, returns in full to that account as an ordinary",
        "  balance. A validator that registered after the genesis and holds no office is removed,",
        "  and its own stake returns too. The validators of the genesis keep their own stakes. No",
        "  reward is owed for this stake: the network has no rule that pays one.",
        "This seat applied that rule to its own State at A:",
    ],
    none: "  None. No account gets a stake back, and no validator is removed.",
    some: "  THESE STAKES RETURN, AND THESE VALIDATORS ARE REMOVED:",
    name: "returned_stakes",
    file: "returned-stakes.txt",
};
/// How the last line begins if there is no row.
const NOTHING: &str = "returned_stakes=0 withdrawals=0 removed_validators=0 returned_sum=0";

/// What the cut pays back and whom it removes, from the old State at `height`.
pub(super) fn list(source: &str, height: u64) -> Result<List> {
    checked(&convert::returned_stakes(source, height)?)
}

/// `found` has one line for each row and then the counts, the sum and the digest of the rows,
/// as `convert-state` prints them. The page and the file repeat these lines unchanged.
fn checked(found: &[String]) -> Result<List> {
    const DIFFERS: &str = "the count of the returned stakes differs from their list";
    let (numbers, rows) = found
        .split_last()
        .filter(|(numbers, _)| numbers.starts_with("returned_stakes="))
        .ok_or("the old State gives no count of the returned stakes")?;
    let (counts, _) = numbers
        .split_once(" returned_stakes_sha256=")
        .ok_or("the old State gives no digest of the returned stakes")?;
    let rows = rows
        .iter()
        .map(|line| row(line))
        .collect::<Result<Vec<_>>>()?;
    let number = |name| value::<usize>(counts, name);
    let mut sum = Quantity::zero();
    for amount in rows.iter().filter_map(|row| row.sum.as_ref()) {
        sum = sum
            .checked_add(amount)
            .map_err(|_| "a sum of the returned stakes is out of range")?;
    }
    if rows.is_empty() != (counts == NOTHING)
        || rows.len() != number("returned_stakes")? + number("removed_validators")?
        || sum != value::<Quantity>(counts, "returned_sum")?
    {
        return Err(DIFFERS.into());
    }
    let list = List::counted(&STAKES, rows, counts.to_owned())?;
    if list.numbers() != *numbers {
        return Err(DIFFERS.into());
    }
    Ok(list)
}

/// One row, taken apart. It holds addresses, keys and numbers of accounts that signed for it
/// themselves, and no name.
fn row(line: &str) -> Result<Row> {
    let account = |name| value::<String>(line, name);
    let validator = account("validator")?;
    let (table, reason, owner, sum) = if line.starts_with("returned_stake ") {
        let owner = account("owner")?;
        let sum = value::<Quantity>(line, "bonded")?
            .checked_add(&value(line, "waiting")?)
            .map_err(|_| "a returned stake is out of range")?;
        let reason = if owner == validator {
            "the own stake of a validator that is removed"
        } else {
            "the stake of another account than the validator"
        };
        ("public_lane_stake_shares", reason, owner, Some(sum))
    } else if line.starts_with("removed_validator ") {
        let reason = "registered after the genesis and holds no office";
        ("public_lane_validators", reason, validator, None)
    } else {
        return Err("a returned stake has an unknown form".into());
    };
    Ok(Row {
        line: line.to_owned(),
        table,
        reason,
        owners: vec![owner],
        sum,
        named_by_others: false,
        kept: None,
    })
}

/// The value behind `name=` in a line of such values.
fn value<T: FromStr>(line: &str, name: &str) -> Result<T> {
    line.split(' ')
        .find_map(|word| word.strip_prefix(name)?.strip_prefix('='))
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("a line about the returned stakes has no readable {name}").into())
}

#[cfg(test)]
#[path = "returned_stakes/tests.rs"]
pub(super) mod tests;
