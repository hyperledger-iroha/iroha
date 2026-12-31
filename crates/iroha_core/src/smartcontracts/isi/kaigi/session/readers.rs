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
//! For a row as it was at an earlier height the same rule must have held at that height as well.
//! Nobody else learns from this rule whether a row exists. An auditor needs `CanReadStateRow`.

use super::*;
use crate::state::KeyedExecution;
use iroha_data_model::kaigi::session::KaigiDepositV1;
use norito::codec::Encode as _;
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
        self.opens(
            row,
            world.kaigi_calls().get(row.call()),
            |call| {
                let seats = seats_in_lineage(world, call, &self.lineage).ok()?;
                Some(
                    seats
                        .into_iter()
                        .next()
                        .map(|(_, seat)| seat)
                        .unwrap_or_default(),
                )
            },
            |deposit| world.kaigi_deposits().get(deposit).is_some(),
        )
    }

    /// Whether `row` was already open to this reader at an earlier `execution`.
    ///
    /// The reader counts every account ID it has now. This never replaces [`Self::may_read`].
    #[must_use]
    pub fn could_read(&self, execution: &KeyedExecution, row: &KaigiRow) -> bool {
        // The order of `seats_in_lineage`: a live seat, then a ban, then an invitation.
        let order = |seat: &KaigiSeatV1| match (seat.page, seat.admission) {
            (Some(_), _) => 0,
            (None, KaigiAdmissionV1::Banned) => 1,
            (None, KaigiAdmissionV1::Invited) => 2,
            (None, KaigiAdmissionV1::Undecided) => 3,
        };
        let Ok(call) = execution.row::<KaigiCallV1>("world.kaigi_calls", &row.call().encode())
        else {
            return false;
        };
        self.opens(
            row,
            call.as_ref(),
            |call| {
                let seats = self
                    .lineage
                    .iter()
                    .map(|owner| {
                        execution.row("world.kaigi_seats", &seat_key(call, owner).encode())
                    })
                    .collect::<Result<Vec<Option<KaigiSeatV1>>, _>>()
                    .ok()?;
                let seats = seats.into_iter().flatten();
                // As there, one participant never holds two live seats.
                (seats.clone().filter(|seat| seat.page.is_some()).count() <= 1)
                    .then(|| seats.min_by_key(order).unwrap_or_default())
            },
            |deposit| {
                execution
                    .row::<KaigiDepositV1>("world.kaigi_deposits", &deposit.encode())
                    .is_ok_and(|deposit| deposit.is_some())
            },
        )
    }

    /// The rule itself, over the call, the seat that decides for this reader, and the deposits
    /// of one version of the ledger. `seat` returns `None` if the seat rows cannot be trusted.
    fn opens(
        &self,
        row: &KaigiRow,
        call: Option<&KaigiCallV1>,
        seat: impl FnOnce(&KaigiId) -> Option<KaigiSeatV1>,
        holds_deposit: impl Fn(&KaigiSeatKeyV1) -> bool,
    ) -> bool {
        let Some(call) = call else {
            return false;
        };
        if self.lineage.contains(&call.host) {
            return true;
        }
        match row {
            KaigiRow::Seat(key) | KaigiRow::Deposit(key) => self.lineage.contains(&key.owner),
            KaigiRow::Page(_) => seat(&call.id).is_some_and(|seat| seat.page.is_some()),
            KaigiRow::Call(_) => {
                let Some(seat) = seat(&call.id) else {
                    return false;
                };
                // Whoever paid can follow the call until the money is settled.
                seat.page.is_some()
                    || policy_admits(call.room_policy, seat.admission)
                    || self
                        .lineage
                        .iter()
                        .any(|owner| holds_deposit(&seat_key(&call.id, owner)))
            }
        }
    }
}
