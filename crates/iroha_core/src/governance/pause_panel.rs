//! Parliament's citizen observation for the separate public SCCP pause panel.
//!
//! G0 reads all three tables at the parent cut. Current seat checks read all
//! three from the same immutable transaction, block or query observation.
//! Neither validator penalties nor referendum lock slashes affect citizenship.

use crate::state::{CitizenshipRecord, WorldBlock, WorldReadOnly, parliament_anonymous_tables};
use iroha_data_model::account::{AccountId, commitment::ACCOUNT_ID_LEN};
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly;
use norito::core::DecodeFromSlice;

/// Sparse native Parliament restrictions. User contracts cannot write or delete
/// these original cells. Reading them does not grant authority to impose one.
pub(crate) const RESTRICTION_ROOT: &str = "sc/native/parliament_citizen_v1/";
const SLASH: &str = "slashed_until_ms/";
const SUSPENSION: &str = "suspended_until_ms/";

/// The V1 key declares the fixed Norito u64 payload. A present restriction
/// must have one nonzero exclusive deadline. Bad bytes never grant a seat.
fn expired<'a>(
    account: &AccountId,
    kind: &str,
    time: u64,
    read: impl Fn(&str) -> Option<&'a Vec<u8>>,
) -> bool {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut key = [0; RESTRICTION_ROOT.len() + SUSPENSION.len() + 2 * ACCOUNT_ID_LEN];
    let len = RESTRICTION_ROOT.len() + kind.len();
    key[..RESTRICTION_ROOT.len()].copy_from_slice(RESTRICTION_ROOT.as_bytes());
    key[RESTRICTION_ROOT.len()..len].copy_from_slice(kind.as_bytes());
    for (dst, byte) in key[len..]
        .chunks_exact_mut(2)
        .zip(account.id_bytes().as_bytes())
    {
        dst[0] = HEX[usize::from(byte >> 4)];
        dst[1] = HEX[usize::from(byte & 15)];
    }
    let path = std::str::from_utf8(&key[..len + 2 * ACCOUNT_ID_LEN]).expect("ASCII native key");
    read(path).is_none_or(|bytes| {
        matches!(u64::decode_from_slice(bytes), Ok((until, n)) if n == bytes.len() && until != 0 && time >= until)
    })
}

/// The same predicate for a parent snapshot and each later current observation.
fn eligible<'a>(
    account: &AccountId,
    citizen: &CitizenshipRecord,
    minimum: &Quantity,
    time: u64,
    read: impl Fn(&str) -> Option<&'a Vec<u8>>,
) -> bool {
    citizen.owner == *account
        && parliament_anonymous_tables::meets_citizenship_bond(citizen, minimum)
        && expired(account, SLASH, time, &read)
        && expired(account, SUSPENSION, time, read)
}

/// Look up the original account and current bond, without retaining an
/// account, a bond, or a sanction across observations.
pub(crate) fn eligible_now(
    world: &(impl WorldReadOnly + ?Sized),
    account: &AccountId,
    minimum: &Quantity,
    time: u64,
) -> bool {
    world.citizens().get(account).is_some_and(|citizen| {
        world.accounts().get(account).is_some()
            && eligible(account, citizen, minimum, time, |key| {
                world.smart_contract_state().get(key)
            })
    })
}

/// Only the immutable original parent contributes to a pre-boundary draw.
/// Count the entire registry, including inactive rows. Never allow an
/// oversized registry to select from a truncated prefix.
pub(crate) fn parent_draw<'a>(
    world: &'a WorldBlock<'_>,
    minimum: &Quantity,
    time: u64,
    seed: &[u8; 32],
    members: &mut [Option<&'a AccountId>],
) -> Result<Option<usize>, norito::core::DecodeAttemptError> {
    use iroha_data_model::governance::types::MAX_PARLIAMENT_CITIZENS_V1;

    let mut citizens = world.citizens.iter_before_block();
    let candidates = citizens
        .by_ref()
        .take(MAX_PARLIAMENT_CITIZENS_V1 as usize)
        .filter_map(|(account, citizen)| {
            (world.accounts.get_before_block(account).is_some()
                && eligible(account, citizen, minimum, time, |key| {
                    world.smart_contract_state.get_before_block(key)
                }))
            .then_some(account)
        });
    let result = super::draw::pause_panel_ranking(seed, candidates, members)?;
    if citizens.next().is_some() {
        members.fill(None);
        return Ok(None);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
