//! What one account can see and do in the native escrows and the court docket.
//!
//! Each check restates the condition of the instruction that it names, so a client can offer
//! exactly the actions that execution accepts.

use iroha_data_model::{
    account::AccountId,
    escrow::{AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus, EscrowId},
};
use mv::storage::StorageReadOnly;

use super::{CAN_RESOLVE_ESCROW_DISPUTE, controlled};
use crate::{
    smartcontracts::isi::helpers::account_holds,
    state::{WorldReadOnly, range_bounds::index_members_after},
};

/// An escrow instruction that execution accepts from the account in the next block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetEscrowActionV1 {
    /// Become the buyer of an open escrow.
    Accept,
    /// Say that the payment outside the ledger was sent.
    MarkPaymentSent,
    /// Release the asset to the buyer.
    Release,
    /// Take the asset back.
    Cancel,
    /// Put the escrow before the court.
    OpenDispute,
    /// Split the disputed asset between the parties.
    ResolveDispute,
}

/// A bounded page of escrows in ascending ID order.
#[derive(Debug)]
pub struct AssetEscrowPageV1<'world> {
    /// Rows of the page.
    pub records: Vec<&'world AssetEscrowRecord>,
    /// Whether at least one more row follows.
    pub has_more: bool,
}

/// Whether `account` holds the court permission, directly or through a role.
pub fn may_resolve_disputes(world: &impl WorldReadOnly, account: &AccountId) -> bool {
    account_holds(world, account, |permission| {
        permission.name() == CAN_RESOLVE_ESCROW_DISPUTE
    })
}

/// The escrows in which `account` is the seller or the buyer, after `after`.
pub fn party_escrows<'world>(
    world: &'world impl WorldReadOnly,
    account: &AccountId,
    after: Option<&EscrowId>,
    limit: usize,
) -> AssetEscrowPageV1<'world> {
    let mut sold = index_members_after(world.asset_escrows_by_seller(), account, after).peekable();
    let mut bought = index_members_after(world.asset_escrows_by_buyer(), account, after).peekable();
    let merged = std::iter::from_fn(|| match (sold.peek(), bought.peek()) {
        (Some(left), Some(right)) => match left.cmp(right) {
            std::cmp::Ordering::Less => sold.next(),
            std::cmp::Ordering::Greater => bought.next(),
            // Nobody accepts an own escrow, but one row must never fill two places.
            std::cmp::Ordering::Equal => {
                bought.next();
                sold.next()
            }
        },
        (Some(_), None) => sold.next(),
        (None, _) => bought.next(),
    });
    page(world, merged, limit)
}

/// The escrows in `status`, after `after`.
pub fn escrows_in_status<'world>(
    world: &'world impl WorldReadOnly,
    status: AssetEscrowStatus,
    after: Option<&EscrowId>,
    limit: usize,
) -> AssetEscrowPageV1<'world> {
    let ids = index_members_after(world.asset_escrows_by_status(), &status, after);
    page(world, ids, limit)
}

fn page<'world>(
    world: &'world impl WorldReadOnly,
    ids: impl Iterator<Item = &'world EscrowId>,
    limit: usize,
) -> AssetEscrowPageV1<'world> {
    let mut records: Vec<_> = ids
        .filter_map(|id| world.asset_escrows().get(id))
        .take(limit.saturating_add(1))
        .collect();
    let has_more = records.len() > limit;
    records.truncate(limit);
    AssetEscrowPageV1 { records, has_more }
}

/// Whether `account` may read `record`.
///
/// The parties always may. The court reads the escrows that are or were before it. Everyone
/// reads an open marketplace offer, because anyone can accept it.
pub fn may_read_escrow(
    world: &impl WorldReadOnly,
    record: &AssetEscrowRecord,
    account: &AccountId,
) -> bool {
    record.seller == *account
        || record.buyer.as_ref() == Some(account)
        || match record.status {
            AssetEscrowStatus::Open => record.kind == AssetEscrowKind::Marketplace,
            AssetEscrowStatus::Disputed | AssetEscrowStatus::Resolved => {
                may_resolve_disputes(world, account)
            }
            _ => false,
        }
}

/// The marketplace instructions that execution accepts from `account` for `record`.
///
/// `court` is the result of [`may_resolve_disputes`] for the account.
pub fn escrow_actions(
    world: &impl WorldReadOnly,
    record: &AssetEscrowRecord,
    account: &AccountId,
    court: bool,
) -> Vec<AssetEscrowActionV1> {
    use AssetEscrowActionV1 as Action;

    if record.kind != AssetEscrowKind::Marketplace
        || controlled::reject_generic_mutation(world, &record.id).is_err()
    {
        return Vec::new();
    }
    let seller = record.seller == *account;
    let buyer = record.buyer.as_ref() == Some(account);
    let (allowed, action): (&[bool], &[Action]) = match record.status {
        AssetEscrowStatus::Open => (&[!seller, seller], &[Action::Accept, Action::Cancel]),
        AssetEscrowStatus::Accepted => (
            &[buyer, seller, seller || buyer],
            &[Action::MarkPaymentSent, Action::Cancel, Action::OpenDispute],
        ),
        AssetEscrowStatus::PaymentSent => (
            &[seller, seller || buyer],
            &[Action::Release, Action::OpenDispute],
        ),
        AssetEscrowStatus::Disputed => (&[court], &[Action::ResolveDispute]),
        _ => (&[], &[]),
    };
    allowed
        .iter()
        .zip(action)
        .filter_map(|(allowed, action)| allowed.then_some(*action))
        .collect()
}
