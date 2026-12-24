//! The one use of every ticket, on disk, and every channel's share of that record.
//!
//! An issuer signs as many tickets as it likes. Without a share, one call could fill the ledger
//! and keep the members of every other call out.
use super::{End, revocations::Channel};
use crate::store_clock;
use iroha_crypto::soranet::replay::{
    PersistentReplayLedger, ReplayInsertStatus as Status, ReplayLedgerLimits,
};
use iroha_data_model::soranet::{
    RelayId,
    kaigi_route::{
        KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1, KaigiRouteCloseV1 as Close, KaigiRouteError,
        KaigiRouteGrantBodyV1, KaigiRouteTicketV1,
    },
};
use std::{collections::HashMap, path::PathBuf, time::Duration};
use tracing::warn;

const NAMESPACE: &[u8] = b"iroha.soranet.kaigi.route.replay.v1";
/// Unexpired tickets a channel can have for each session of its grant: enough to open, renew and
/// come back twice within one open window.
const TICKETS_PER_SESSION: usize = 4;

/// Tickets that one relay has spent.
pub(super) struct Replays {
    ledger: PersistentReplayLedger,
    /// When the open windows end of the tickets that each channel spent since the relay started.
    /// The ledger has a record of every one, so its capacity bounds them all together.
    spent: HashMap<Channel, Vec<u64>>,
}
impl Replays {
    /// Open the ledger and prove that it can be written. Fails when an earlier wrong clock would
    /// make it refuse honest tickets.
    pub(super) fn open(
        path: PathBuf,
        relay_id: &RelayId,
        capacity: usize,
        now_ms: u64,
    ) -> Result<Self, String> {
        // A ticket opens a route only inside its open window. After that the window check
        // refuses it, so its record lives no longer.
        let limits = ReplayLedgerLimits::new(capacity, KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1)
            .map_err(|error| error.to_string())?;
        let namespace = [NAMESPACE, relay_id.as_slice()].concat();
        let ledger = PersistentReplayLedger::load(path, &namespace, limits, now_ms)
            .map_err(|error| error.to_string())?;
        let lead = Duration::from_millis(ledger.clock_lead_ms(now_ms));
        store_clock::check("Kaigi replay ledger", lead)?;
        Ok(Self {
            ledger,
            spent: HashMap::new(),
        })
    }

    /// Most unexpired tickets of one channel. No channel gets more than half of the ledger.
    fn share(&self, grant: &KaigiRouteGrantBodyV1) -> usize {
        usize::try_from(grant.max_sessions)
            .unwrap_or(usize::MAX)
            .saturating_mul(TICKETS_PER_SESSION)
            .min(self.ledger.capacity().div_ceil(2))
    }

    /// Spend a verified ticket. Its use is on disk when this succeeds. A ticket that was used
    /// before, or that finds no room, is refused without a disk write.
    pub(super) fn spend(
        &mut self,
        grant: &KaigiRouteGrantBodyV1,
        ticket: &KaigiRouteTicketV1,
        now_ms: u64,
    ) -> Result<(), End> {
        let id = ticket.replay_id(&grant.issuer_public_key);
        let open_before_ms = ticket.body.open_before_ms;
        let status = self.ledger.preflight(&id, open_before_ms, now_ms);
        if status == Status::Expired && open_before_ms > now_ms {
            warn!("the clock went back, so the Kaigi replay ledger refuses honest tickets");
            return Err(End::CLOCK_WENT_BACK);
        }
        accepted(status)?;
        self.spent.retain(|_, windows| {
            windows.retain(|end| *end > now_ms);
            !windows.is_empty()
        });
        let channel = Channel::of(grant);
        if self.spent.get(&channel).map_or(0, Vec::len) >= self.share(grant) {
            return Err(End::new(Close::Busy, "replay_channel_capacity"));
        }
        let recorded = self.ledger.insert(id, open_before_ms, now_ms);
        // The ledger keeps a record in memory also when it could not write it.
        if matches!(recorded, Ok(Status::Accepted) | Err(_)) {
            self.spent.entry(channel).or_default().push(open_before_ms);
        }
        accepted(recorded.map_err(End::store)?)
    }
}
fn accepted(status: Status) -> Result<(), End> {
    match status {
        Status::Accepted => Ok(()),
        Status::Duplicate => Err(End::new(Close::Refused, "credential_replayed")),
        Status::Expired => Err(KaigiRouteError::Expired.into()),
        Status::TtlExceeded => Err(KaigiRouteError::Window.into()),
        Status::Capacity => Err(End::new(Close::Busy, "replay_capacity")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::tests::secure_test_tempdir;
    use iroha_data_model::soranet::kaigi_route::KaigiRouteTicketBodyV1;
    use std::path::Path;

    const RELAY: RelayId = [0x33; 32];
    const NOW: u64 = 1_800_000_000_000;
    const WINDOW: u64 = KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1;

    fn open(directory: &Path, capacity: usize) -> Replays {
        let path = directory.join("replays.norito");
        Replays::open(path, &RELAY, capacity, NOW).expect("replay ledger")
    }
    fn grant(issuer: u8, channel: u8) -> KaigiRouteGrantBodyV1 {
        KaigiRouteGrantBodyV1 {
            hub_public_key: [1; 32],
            channel_id: [channel; 32],
            issuer_public_key: [issuer; 32],
            max_sessions: 8,
            max_session_bytes: 1,
            valid_after_ms: NOW - 1,
            expires_at_ms: NOW + 10 * WINDOW,
        }
    }
    /// The ledger trusts its caller to verify signatures, so the fixture carries none.
    fn ticket(
        grant: &KaigiRouteGrantBodyV1,
        session: u8,
        open_before_ms: u64,
    ) -> KaigiRouteTicketV1 {
        KaigiRouteTicketV1 {
            body: KaigiRouteTicketBodyV1 {
                channel_id: grant.channel_id,
                relay_id: RELAY,
                route_id: [0x44; 32],
                session_id: [session; 32],
                renews: None,
                holder_public_key: [4; 32],
                generation: 0,
                may_broadcast: false,
                max_bytes: 1,
                valid_after_ms: NOW,
                open_before_ms,
                expires_at_ms: open_before_ms,
            },
            signature: [0; 64],
        }
    }
    fn reason(outcome: Result<(), End>) -> (Close, &'static str) {
        let end = outcome.expect_err("a refusal");
        (end.code, end.reason)
    }
    const FULL_CHANNEL: (Close, &str) = (Close::Busy, "replay_channel_capacity");
    const FULL_LEDGER: (Close, &str) = (Close::Busy, "replay_capacity");
    const REPLAYED: (Close, &str) = (Close::Refused, "credential_replayed");

    #[test]
    fn a_channel_fills_its_share_and_leaves_the_rest_to_others() {
        let directory = secure_test_tempdir();
        let mut replays = open(directory.path(), 4);
        let mut greedy = grant(2, 1);
        for session in 1..=2 {
            replays
                .spend(&greedy, &ticket(&greedy, session, NOW + WINDOW), NOW)
                .expect("inside the share");
        }
        for session in 3..=20 {
            let refused = replays.spend(&greedy, &ticket(&greedy, session, NOW + WINDOW), NOW);
            assert_eq!(reason(refused), FULL_CHANNEL);
        }
        assert_eq!(replays.ledger.active_len_at(NOW), 2);
        // A later grant for the same channel brings no second share.
        greedy.expires_at_ms += 1;
        let refused = replays.spend(&greedy, &ticket(&greedy, 3, NOW + WINDOW), NOW);
        assert_eq!(reason(refused), FULL_CHANNEL);
        // A used ticket is a replay also while the share is full.
        let refused = replays.spend(&greedy, &ticket(&greedy, 1, NOW + WINDOW), NOW);
        assert_eq!(reason(refused), REPLAYED);

        // A session identifier opens one route for all channels of its issuer.
        let other = grant(2, 9);
        let refused = replays.spend(&other, &ticket(&other, 1, NOW + WINDOW), NOW);
        assert_eq!(reason(refused), REPLAYED);
        // Another channel has a share of its own. So has another issuer, which can also reuse the
        // channel and session identifiers of the first one.
        for (other, session) in [(other, 21), (grant(3, 1), 1)] {
            replays
                .spend(&other, &ticket(&other, session, NOW + WINDOW), NOW)
                .expect("a share of its own");
        }
    }

    #[test]
    fn a_share_follows_the_sessions_of_the_grant_up_to_half_the_ledger() {
        let directory = secure_test_tempdir();
        let mut grant = grant(2, 1);
        for (capacity, max_sessions, share) in
            [(64, 1, 4), (64, 8, 32), (64, 9, 32), (3, 1, 2), (1, 1, 1)]
        {
            let replays = open(directory.path(), capacity);
            grant.max_sessions = max_sessions;
            assert_eq!(replays.share(&grant), share, "{capacity}, {max_sessions}");
        }
    }

    #[test]
    fn a_share_is_free_again_when_its_windows_end() {
        let directory = secure_test_tempdir();
        let mut replays = open(directory.path(), 2);
        let grant = grant(2, 1);
        replays
            .spend(&grant, &ticket(&grant, 1, NOW + 10), NOW)
            .expect("first ticket");
        let next = ticket(&grant, 2, NOW + WINDOW);
        assert_eq!(reason(replays.spend(&grant, &next, NOW + 9)), FULL_CHANNEL);
        // The refusal spent nothing, so the same ticket opens a route now.
        replays
            .spend(&grant, &next, NOW + 10)
            .expect("the share is free");
        assert_eq!(replays.spent.len(), 1);
        assert_eq!(
            replays.spent.get(&Channel::of(&grant)),
            Some(&vec![NOW + WINDOW])
        );
    }

    #[test]
    fn the_whole_ledger_stays_bounded_and_survives_a_restart() {
        let directory = secure_test_tempdir();
        let [first, second, third] = [grant(2, 1), grant(2, 2), grant(2, 3)];
        let mut replays = open(directory.path(), 2);
        for (grant, session) in [(&first, 1), (&second, 2)] {
            replays
                .spend(grant, &ticket(grant, session, NOW + WINDOW), NOW)
                .expect("room in the ledger");
        }
        let late = ticket(&third, 3, NOW + WINDOW);
        assert_eq!(reason(replays.spend(&third, &late, NOW)), FULL_LEDGER);
        drop(replays);

        let mut replays = open(directory.path(), 2);
        assert!(replays.spent.is_empty());
        let used = ticket(&first, 1, NOW + WINDOW);
        assert_eq!(reason(replays.spend(&first, &used, NOW)), REPLAYED);
        assert_eq!(reason(replays.spend(&third, &late, NOW)), FULL_LEDGER);
    }

    #[test]
    fn a_ledger_from_a_clock_far_ahead_is_not_opened() {
        let directory = secure_test_tempdir();
        let path = directory.path().join("replays.norito");
        let open = |now_ms| Replays::open(path.clone(), &RELAY, 4, now_ms).map(drop);
        open(NOW + 30_000).expect("a new ledger");
        open(NOW).expect("an ordinary correction");
        open(NOW + 30_001).expect("a later time");
        let refused = open(NOW).expect_err("honest tickets would count as expired");
        assert!(refused.contains("Kaigi replay ledger"), "{refused}");
        // Nothing is lost: the ledger opens once the clock has caught up.
        open(NOW + 1).expect("the clock has caught up");
    }

    #[test]
    fn a_clock_that_went_back_sends_members_to_another_relay() {
        let directory = secure_test_tempdir();
        let mut replays = open(directory.path(), 4);
        let grant = grant(2, 1);
        let ahead = NOW + 10 * WINDOW;
        replays
            .spend(&grant, &ticket(&grant, 1, ahead + WINDOW), ahead)
            .expect("a ticket while the clock is ahead");
        let honest = ticket(&grant, 2, NOW + WINDOW);
        assert_eq!(
            reason(replays.spend(&grant, &honest, NOW)),
            (Close::Unavailable, "clock_went_back")
        );
        // A ticket whose own window has ended is still called expired.
        assert_eq!(
            reason(replays.spend(&grant, &honest, NOW + WINDOW)),
            (Close::Expired, "credential_expired")
        );
    }
}
