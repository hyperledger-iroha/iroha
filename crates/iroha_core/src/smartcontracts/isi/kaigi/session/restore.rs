//! Checks that a restored node applies to the typed Kaigi tables before it uses them.
//!
//! Every fact that a handler relies on without looking is checked here once: page counts, the
//! link between a seat row and its roster entry, the number of retained rows, and the money every
//! deposit accounts for. The account index is rebuilt from the same pass.

use super::{rows::CallTables, *};
use iroha_data_model::kaigi::session::KaigiDepositV1;

type Dependencies = KaigiAccountDependencies;

fn broken(call: &KaigiId, reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(format!("restored Kaigi {call} is inconsistent: {reason}").into())
}

/// What one call's rows add up to.
#[derive(Default)]
struct Found {
    live: u32,
    seats: u32,
    deposits: BTreeSet<u64>,
}

/// Which stored routes must still match the registered relays.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::smartcontracts::isi::kaigi) enum Routes {
    /// None yet. A snapshot that is still being staged has no authenticated time.
    Unchecked,
    /// Every route that did not expire. Without a ledger time, that is every route.
    InUse,
}

/// Check one layer of the tables and add its accounts to the index.
///
/// `now_ms` is the ledger time of the layer, if it is known. `domain_holds` says whether the
/// call's domain also holds a call of that name in its metadata, and fails without the domain.
/// `route_holds` checks a route that is still in use.
pub(in crate::smartcontracts::isi::kaigi) fn index_calls(
    tables: &impl CallTables,
    now_ms: Option<u64>,
    routes: Routes,
    dependencies: &mut Dependencies,
    mut domain_holds: impl FnMut(&KaigiId) -> Result<bool, Error>,
    mut route_holds: impl FnMut(&KaigiId, &KaigiRelayRouteV1) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut found = BTreeMap::<&KaigiId, Found>::new();
    let mut index = |call: &KaigiId, account: &AccountId| {
        dependencies
            .entry(account.clone())
            .or_default()
            .insert(rows::dependency_of(call));
    };

    let mut listed_pages = 0_usize;
    for (id, call) in tables.calls().iter() {
        if id != &call.id {
            return Err(broken(id, "the row's key names another call"));
        }
        call.check_bounds().map_err(|error| broken(id, error))?;
        if domain_holds(id)? {
            return Err(broken(id, "the call is also stored in domain metadata"));
        }
        if let Some(now_ms) = now_ms
            && (call.created_at_ms > now_ms
                || call.ended_at_ms.is_some_and(|ended| ended > now_ms)
                || call.total_duration_ms > now_ms - call.created_at_ms)
        {
            return Err(broken(id, "it is later than the restored ledger time"));
        }
        let entry = found.entry(id).or_default();
        for (number, seats) in call.pages.iter().enumerate() {
            let page = u16::try_from(number).map_err(|_| broken(id, "too many pages"))?;
            let row = tables.pages().get(&KaigiRosterPageKeyV1 {
                call: id.clone(),
                page,
            });
            let Some(row) = row else {
                if *seats == 0 {
                    continue;
                }
                return Err(broken(id, "a roster page is missing"));
            };
            row.check(call, page).map_err(|error| broken(id, error))?;
            listed_pages += 1;
            entry.live += u32::from(*seats);
            for live in &row.seats {
                let seat = tables.seats().get(&rows::seat_key(id, &live.owner));
                if seat.is_none_or(|seat| {
                    seat.page != Some(page)
                        || seat.sequence != live.sequence
                        || seat.admission != KaigiAdmissionV1::Undecided
                }) {
                    return Err(broken(id, "a live seat has no matching retained row"));
                }
                index(id, &live.owner);
            }
        }
        if let Some(route) = &call.relay_route {
            if routes == Routes::InUse && now_ms.is_none_or(|now_ms| route.expiry_ms > now_ms) {
                route_holds(id, route)?;
            }
            for hop in &route.hops {
                index(id, &hop.relay_id);
            }
        }
        if call.status == KaigiStatus::Active || call.open_deposits > 0 {
            index(id, &call.host);
        }
    }
    if listed_pages != tables.pages().len() {
        return Err(Error::InvariantViolation(
            "restored Kaigi roster pages belong to no call".into(),
        ));
    }

    let mut live_rows = BTreeMap::<&KaigiId, u32>::new();
    for (key, seat) in tables.seats().iter() {
        let id = &key.call;
        let (Some(call), Some(entry)) = (tables.calls().get(id), found.get_mut(id)) else {
            return Err(broken(id, "a seat row belongs to no call"));
        };
        entry.seats += 1;
        if call.status == KaigiStatus::Ended {
            // The rows of a closed call only wait for removal.
            continue;
        }
        if seat.page.is_some() {
            *live_rows.entry(id).or_default() += 1;
        }
        let allowed = match seat.admission {
            KaigiAdmissionV1::Undecided => true,
            KaigiAdmissionV1::Invited => call.room_policy == KaigiRoomPolicy::Authenticated,
            KaigiAdmissionV1::Banned => call.room_policy == KaigiRoomPolicy::Public,
        };
        if key.owner == call.host
            || seat.sequence == 0
            || !allowed
            || seat.is_vacant(call.privacy_mode)
        {
            return Err(broken(id, "a seat row does not fit the call"));
        }
    }

    for (key, deposit) in tables.deposits().iter() {
        let id = &key.call;
        let (Some(call), Some(entry)) = (tables.calls().get(id), found.get_mut(id)) else {
            return Err(broken(id, "a deposit belongs to no call"));
        };
        let live = call.status == KaigiStatus::Active
            && tables
                .seats()
                .get(key)
                .is_some_and(|seat| seat.page.is_some());
        check_deposit(call, deposit, live, now_ms).map_err(|reason| broken(id, reason))?;
        if !entry.deposits.insert(deposit.serial) {
            return Err(broken(id, "two deposits have the same serial number"));
        }
        index(id, &key.owner);
    }

    for (id, call) in tables.calls().iter() {
        let entry = &found[id];
        if entry.seats != call.retained_seats
            || (call.status == KaigiStatus::Active
                && live_rows.get(id).copied().unwrap_or(0) != entry.live)
            || entry.deposits.len() != usize::try_from(call.open_deposits).unwrap_or(usize::MAX)
        {
            return Err(broken(id, "its header counts other rows than are stored"));
        }
    }
    Ok(())
}

fn check_deposit(
    call: &KaigiCallV1,
    deposit: &KaigiDepositV1,
    live: bool,
    now_ms: Option<u64>,
) -> Result<(), &'static str> {
    let Some(tariff) = &call.tariff else {
        return Err("a call without a tariff has a deposit");
    };
    if deposit.serial >= call.next_deposit {
        return Err("a deposit has a serial number that was never issued");
    }
    if deposit.funded < tariff.price_per_minute || deposit.held().is_err() {
        return Err("a deposit paid out more than it took in");
    }
    let lifetime = call.created_at_ms..=call.closes_at_ms();
    let present = match (deposit.present_since_ms, deposit.departed_at_ms) {
        (Some(since), None) if lifetime.contains(&since) => true,
        (None, Some(departed)) if lifetime.contains(&departed) => false,
        _ => return Err("a deposit has no valid presence"),
    };
    // Closing a call leaves the presence of its members as it was.
    if call.status == KaigiStatus::Active && present != live {
        return Err("a deposit disagrees with the roster about who is present");
    }
    let latest = deposit.present_since_ms.or(deposit.departed_at_ms);
    if now_ms.is_some_and(|now_ms| latest.is_some_and(|latest| latest > now_ms)) {
        return Err("a deposit is later than the restored ledger time");
    }
    let metered = deposit.metered_until(call, now_ms.unwrap_or(u64::MAX));
    if deposit.claimed_ms > metered || metered > call.closes_at_ms() - call.created_at_ms {
        return Err("a deposit counts more time than the call lasted");
    }
    Ok(())
}

/// Check that no two live members of one call are the same participant under two account IDs.
///
/// A lineage whose history cannot be followed is left out. No instruction acts for it, so it
/// cannot use a second seat, and a node must be able to restore the State that contains it.
pub(in crate::smartcontracts::isi::kaigi) fn check_distinct_members(
    world: &impl WorldReadOnly,
) -> Result<(), Error> {
    for (key, page) in world.kaigi_roster_pages().iter() {
        for live in &page.seats {
            // An account that never changed its ID has no other lineage member.
            if world
                .account_rekey_records_by_account()
                .get(&live.owner)
                .is_none()
            {
                continue;
            }
            let Some(graph) = kaigi_rekey_history(world, [live.owner.clone()])?.followed() else {
                continue;
            };
            let lineage = persisted_kaigi_rekey_component(&graph.neighbours, &live.owner);
            let host = world.kaigi_calls().get(&key.call).map(|call| &call.host);
            if host.is_some_and(|host| lineage.contains(host)) {
                return Err(broken(&key.call, "the host is also a member"));
            }
            rows::seats_in_lineage(world, &key.call, &lineage)?;
        }
    }
    Ok(())
}
