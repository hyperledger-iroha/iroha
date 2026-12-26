//! Lookups over the four typed Kaigi tables, and the account index they feed.

use core::ops::{Bound, RangeBounds};

use super::*;
use iroha_data_model::kaigi::session::KaigiDepositV1;
use iroha_primitives::{cmpext::MinMaxExt, impl_as_dyn_key};

/// Position of a seat or deposit row, for a range over one call.
#[derive(PartialEq, Eq, PartialOrd, Ord, Copy, Clone)]
pub struct SeatPosition<'a> {
    call: &'a KaigiId,
    owner: MinMaxExt<&'a AccountId>,
}
impl_as_dyn_key! {
    target: KaigiSeatKeyV1,
    key: SeatPosition<'_>,
    trait: AsSeatPosition
}
impl AsSeatPosition for KaigiSeatKeyV1 {
    fn as_key(&self) -> SeatPosition<'_> {
        SeatPosition {
            call: &self.call,
            owner: (&self.owner).into(),
        }
    }
}

/// All seat or deposit rows of one call.
pub(in crate::smartcontracts::isi::kaigi) struct KaigiSeatsOfCall<'a> {
    start: SeatPosition<'a>,
    end: SeatPosition<'a>,
}
impl<'a> KaigiSeatsOfCall<'a> {
    pub(in crate::smartcontracts::isi::kaigi) fn new(call: &'a KaigiId) -> Self {
        Self {
            start: SeatPosition {
                call,
                owner: MinMaxExt::Min,
            },
            end: SeatPosition {
                call,
                owner: MinMaxExt::Max,
            },
        }
    }
}
impl<'a> RangeBounds<dyn AsSeatPosition + 'a> for KaigiSeatsOfCall<'a> {
    fn start_bound(&self) -> Bound<&(dyn AsSeatPosition + 'a)> {
        Bound::Excluded(&self.start)
    }
    fn end_bound(&self) -> Bound<&(dyn AsSeatPosition + 'a)> {
        Bound::Excluded(&self.end)
    }
}

/// Position of a call, for a range over one domain.
#[derive(PartialEq, Eq, PartialOrd, Ord, Copy, Clone)]
pub struct CallPosition<'a> {
    domain: &'a DomainId,
    name: MinMaxExt<&'a Name>,
}
impl_as_dyn_key! {
    target: KaigiId,
    key: CallPosition<'_>,
    trait: AsCallPosition
}
impl AsCallPosition for KaigiId {
    fn as_key(&self) -> CallPosition<'_> {
        CallPosition {
            domain: &self.domain_id,
            name: (&self.call_name).into(),
        }
    }
}

/// All calls of one domain.
struct CallsOfDomain<'a> {
    start: CallPosition<'a>,
    end: CallPosition<'a>,
}
impl<'a> RangeBounds<dyn AsCallPosition + 'a> for CallsOfDomain<'a> {
    fn start_bound(&self) -> Bound<&(dyn AsCallPosition + 'a)> {
        Bound::Excluded(&self.start)
    }
    fn end_bound(&self) -> Bound<&(dyn AsCallPosition + 'a)> {
        Bound::Excluded(&self.end)
    }
}

/// The first typed call that a domain still holds.
pub(in crate::smartcontracts::isi::kaigi) fn first_call_in_domain<'w>(
    world: &'w impl WorldReadOnly,
    domain: &DomainId,
) -> Option<&'w KaigiId> {
    world
        .kaigi_calls()
        .range(CallsOfDomain {
            start: CallPosition {
                domain,
                name: MinMaxExt::Min,
            },
            end: CallPosition {
                domain,
                name: MinMaxExt::Max,
            },
        })
        .next()
        .map(|(id, _)| id)
}

pub(in crate::smartcontracts::isi::kaigi) fn seat_key(
    call: &KaigiId,
    owner: &AccountId,
) -> KaigiSeatKeyV1 {
    KaigiSeatKeyV1 {
        call: call.clone(),
        owner: owner.clone(),
    }
}

/// Every seat row that belongs to one lineage, the decisive one first.
///
/// One lineage normally has one row. It can have more when an account took over the ID of an
/// account that the host had also invited or banned. A live seat decides first, then a ban, then
/// an invitation, so taking over an ID never lifts a ban.
pub(in crate::smartcontracts::isi::kaigi) fn seats_in_lineage(
    world: &impl WorldReadOnly,
    call: &KaigiId,
    lineage: &BTreeSet<AccountId>,
) -> Result<Vec<(AccountId, KaigiSeatV1)>, Error> {
    let mut rows: Vec<(AccountId, KaigiSeatV1)> = lineage
        .iter()
        .filter_map(|account| {
            let seat = world.kaigi_seats().get(&seat_key(call, account))?;
            Some((account.clone(), *seat))
        })
        .collect();
    if rows.iter().filter(|(_, seat)| seat.page.is_some()).count() > 1 {
        return Err(Error::InvariantViolation(
            "one Kaigi participant holds two live seats".into(),
        ));
    }
    rows.sort_by_key(|(_, seat)| match (seat.page, seat.admission) {
        (Some(_), _) => 0,
        (None, KaigiAdmissionV1::Banned) => 1,
        (None, KaigiAdmissionV1::Invited) => 2,
        (None, KaigiAdmissionV1::Undecided) => 3,
    });
    Ok(rows)
}

/// The account ID that owns a new seat row of the member who can sign as `account`.
///
/// A member who left an open deposit behind returns to it, also under a newer account ID. If the
/// seat went to the new ID, the deposit would run out while its owner is in the call.
pub(in crate::smartcontracts::isi::kaigi) fn owner_of_new_seat(
    world: &impl WorldReadOnly,
    call: &KaigiId,
    lineage: &BTreeSet<AccountId>,
    account: &AccountId,
) -> AccountId {
    lineage
        .iter()
        .find(|owner| {
            let deposit = world.kaigi_deposits().get(&seat_key(call, owner));
            deposit.is_some()
        })
        .unwrap_or(account)
        .clone()
}

/// The roster entry of a live seat.
pub(in crate::smartcontracts::isi::kaigi) fn live_seat<'w>(
    world: &'w impl WorldReadOnly,
    call: &KaigiCallV1,
    owner: &AccountId,
    seat: &KaigiSeatV1,
) -> Result<&'w KaigiLiveSeatV1, Error> {
    seat.page
        .and_then(|page| {
            world.kaigi_roster_pages().get(&KaigiRosterPageKeyV1 {
                call: call.id.clone(),
                page,
            })
        })
        .and_then(|page| page.seat(owner))
        .filter(|live| live.sequence == seat.sequence)
        .ok_or_else(|| {
            Error::InvariantViolation("a live Kaigi seat has no matching roster entry".into())
        })
}

/// Whether a call still needs `account` to exist under a followable account ID.
///
/// It does while the account is in the open call, advertised as one of its relays, or party to
/// money that the call still holds.
pub(in crate::smartcontracts::isi::kaigi) fn depends_on(
    world: &impl WorldReadOnly,
    call: &KaigiCallV1,
    account: &AccountId,
) -> bool {
    let key = seat_key(&call.id, account);
    let open = call.status == KaigiStatus::Active;
    (account == &call.host && (open || call.open_deposits > 0))
        || (open
            && world
                .kaigi_seats()
                .get(&key)
                .is_some_and(|seat| seat.page.is_some()))
        || world.kaigi_deposits().get(&key).is_some()
        || call
            .relay_route
            .iter()
            .flat_map(|route| &route.hops)
            .any(|hop| &hop.relay_id == account)
}

/// Index locator of a typed call.
pub(super) fn dependency_of(call: &KaigiId) -> KaigiAccountDependencyLocator {
    (
        KAIGI_DEPENDENCY_TYPED_CALL,
        call.domain_id.clone(),
        call.call_name.clone(),
    )
}

/// Bring one account's index entry for `call` in line with the tables.
///
/// Call it after the tables changed, for every account whose part in the call may have changed.
pub(in crate::smartcontracts::isi::kaigi) fn sync_dependency(
    stx: &mut StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    account: &AccountId,
) {
    let dependency = dependency_of(&call.id);
    let wanted = depends_on(&stx.world, call, account);
    let indexed = index_contains(&stx.world.kaigi_account_dependencies, account, &dependency);
    if wanted == indexed {
        return;
    }
    let changes = if wanted {
        KaigiDependencyChanges {
            added: vec![account],
            removed: Vec::new(),
        }
    } else {
        KaigiDependencyChanges {
            added: Vec::new(),
            removed: vec![account],
        }
    };
    apply_kaigi_account_dependency_replacement(stx, &dependency, changes);
}

/// The four typed tables at one point of the ledger's history.
///
/// A restart checks two of them: the current one, and the one before the last block, which the
/// node needs when it takes that block back.
pub(in crate::smartcontracts::isi::kaigi) trait CallTables {
    fn calls(&self) -> &impl StorageReadOnly<KaigiId, KaigiCallV1>;
    fn pages(
        &self,
    ) -> &impl StorageReadOnly<KaigiRosterPageKeyV1, iroha_data_model::kaigi::session::KaigiRosterPageV1>;
    fn seats(&self) -> &impl StorageReadOnly<KaigiSeatKeyV1, KaigiSeatV1>;
    fn deposits(&self) -> &impl StorageReadOnly<KaigiSeatKeyV1, KaigiDepositV1>;
}

/// The current tables.
pub(in crate::smartcontracts::isi::kaigi) struct Current<'w, W>(
    pub(in crate::smartcontracts::isi::kaigi) &'w W,
);
impl<W: WorldReadOnly> CallTables for Current<'_, W> {
    fn calls(&self) -> &impl StorageReadOnly<KaigiId, KaigiCallV1> {
        self.0.kaigi_calls()
    }
    fn pages(
        &self,
    ) -> &impl StorageReadOnly<KaigiRosterPageKeyV1, iroha_data_model::kaigi::session::KaigiRosterPageV1>
    {
        self.0.kaigi_roster_pages()
    }
    fn seats(&self) -> &impl StorageReadOnly<KaigiSeatKeyV1, KaigiSeatV1> {
        self.0.kaigi_seats()
    }
    fn deposits(&self) -> &impl StorageReadOnly<KaigiSeatKeyV1, KaigiDepositV1> {
        self.0.kaigi_deposits()
    }
}

/// The tables before the last block. Dropping them leaves the stored journals as they are.
pub(in crate::smartcontracts::isi::kaigi) struct Previous<'w> {
    calls: mv::storage::Block<'w, KaigiId, KaigiCallV1>,
    pages: mv::storage::Block<
        'w,
        KaigiRosterPageKeyV1,
        iroha_data_model::kaigi::session::KaigiRosterPageV1,
    >,
    seats: mv::storage::Block<'w, KaigiSeatKeyV1, KaigiSeatV1>,
    deposits: mv::storage::Block<'w, KaigiSeatKeyV1, KaigiDepositV1>,
}
impl<'w> Previous<'w> {
    pub(in crate::smartcontracts::isi::kaigi) fn of(world: &'w World) -> Self {
        Self {
            calls: world.kaigi_calls.block_and_revert(),
            pages: world.kaigi_roster_pages.block_and_revert(),
            seats: world.kaigi_seats.block_and_revert(),
            deposits: world.kaigi_deposits.block_and_revert(),
        }
    }
}
impl CallTables for Previous<'_> {
    fn calls(&self) -> &impl StorageReadOnly<KaigiId, KaigiCallV1> {
        &self.calls
    }
    fn pages(
        &self,
    ) -> &impl StorageReadOnly<KaigiRosterPageKeyV1, iroha_data_model::kaigi::session::KaigiRosterPageV1>
    {
        &self.pages
    }
    fn seats(&self) -> &impl StorageReadOnly<KaigiSeatKeyV1, KaigiSeatV1> {
        &self.seats
    }
    fn deposits(&self) -> &impl StorageReadOnly<KaigiSeatKeyV1, KaigiDepositV1> {
        &self.deposits
    }
}
