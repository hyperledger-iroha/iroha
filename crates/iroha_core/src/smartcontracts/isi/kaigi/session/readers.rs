//! Who may read the stored rows of a call without a separate grant.
//!
//! A row is open to the people that it is about, for as long as it is about them:
//!
//! | row | readers |
//! | --- | --- |
//! | call | the host, live members, invited accounts, payers; in a public room anyone not banned |
//! | roster page | the host and live members |
//! | seat | its owner and the host |
//! | deposit | its owner and the host |
//!
//! The answer comes from the present State and not from a grant, so an eviction ends it at once.
//! Nobody else learns from this rule whether a row exists. An auditor needs `CanReadStateRow`.

use super::*;
use rows::seats_in_lineage;

/// One stored row of a typed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KaigiRow {
    /// `world.kaigi_calls`
    Call(KaigiId),
    /// `world.kaigi_roster_pages`
    Page(KaigiRosterPageKeyV1),
    /// `world.kaigi_seats`
    Seat(KaigiSeatKeyV1),
    /// `world.kaigi_deposits`
    Deposit(KaigiSeatKeyV1),
}

impl KaigiRow {
    /// Read a table name and an exact stored key. Another table or encoding is no Kaigi row.
    #[must_use]
    pub fn parse(table: &str, key: &[u8]) -> Option<Self> {
        fn exact<T: norito::codec::Decode>(bytes: &[u8]) -> Option<T> {
            let key =
                norito::codec::decode_bare_with_layout(bytes, norito::core::WireLayout::Compact)
                    .ok()?;
            norito::codec::verify_exact_payload(&key, bytes).ok()?;
            Some(key)
        }
        match table {
            "world.kaigi_calls" => exact(key).map(Self::Call),
            "world.kaigi_roster_pages" => exact(key).map(Self::Page),
            "world.kaigi_seats" => exact(key).map(Self::Seat),
            "world.kaigi_deposits" => exact(key).map(Self::Deposit),
            _ => None,
        }
    }

    const fn call(&self) -> &KaigiId {
        match self {
            Self::Call(call) => call,
            Self::Page(key) => &key.call,
            Self::Seat(key) | Self::Deposit(key) => &key.call,
        }
    }
}

/// A registered account with every account ID that it had before.
#[derive(Debug)]
pub struct KaigiReader {
    lineage: BTreeSet<AccountId>,
}

impl KaigiReader {
    /// Follow the ID history of `account`, or return `None` if typed calls are not selected, or
    /// if `account` is not the ID that can sign now.
    #[must_use]
    pub fn new(world: &impl WorldReadOnly, account: &AccountId) -> Option<Self> {
        if !crate::runtime::kaigi_sessions_enabled(world.runtime_selection()).unwrap_or(false) {
            return None;
        }
        let graph = persisted_kaigi_rekey_graph(world, [account.clone()]).ok()?;
        let current = registered_kaigi_successor(world, account, &graph)?;
        (current == *account).then(|| Self {
            lineage: persisted_kaigi_rekey_component(&graph.neighbours, account),
        })
    }

    /// Whether the present State opens `row` to this reader.
    #[must_use]
    pub fn may_read(&self, world: &impl WorldReadOnly, row: &KaigiRow) -> bool {
        let Some(call) = world.kaigi_calls().get(row.call()) else {
            return false;
        };
        if self.lineage.contains(&call.host) {
            return true;
        }
        let decisive = || {
            seats_in_lineage(world, &call.id, &self.lineage)
                .ok()
                .map(|seats| seats.into_iter().next().map(|(_, seat)| seat))
        };
        match row {
            KaigiRow::Seat(key) | KaigiRow::Deposit(key) => self.lineage.contains(&key.owner),
            KaigiRow::Page(_) => decisive().flatten().is_some_and(|seat| seat.page.is_some()),
            KaigiRow::Call(_) => {
                let Some(seat) = decisive() else {
                    return false;
                };
                let seat = seat.unwrap_or_default();
                // Whoever paid can follow the call until the money is settled.
                seat.page.is_some()
                    || policy_admits(call.room_policy, seat.admission)
                    || self.lineage.iter().any(|owner| {
                        world
                            .kaigi_deposits()
                            .get(&seat_key(&call.id, owner))
                            .is_some()
                    })
            }
        }
    }
}
