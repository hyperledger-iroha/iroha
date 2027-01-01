//! The watch over a Solana route: every certificate that its program took, newest first.

use iroha_data_model::sccp::deployment::SccpSolanaDeploymentV1;
use iroha_sccp::light_client::solana::SOLANA_MAINNET_GENESIS_HASH;
use iroha_sccp_rpc::solana::{
    SolanaClient,
    history::{SolanaEntryV1, SolanaTransactionId},
};

use super::*;

/// How far the history of one route was inspected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SolanaCursor {
    /// Everything from here down to `older` was inspected.
    newest: Option<SolanaEntryV1>,
    /// An unfinished walk down to `newest`: its first and its last inspected transaction.
    walk: Option<(SolanaEntryV1, SolanaEntryV1)>,
    /// The next transaction of the walk down to the one that opened the route.
    older: Option<SolanaEntryV1>,
    deferred: Option<Deferred<SolanaEntryV1>>,
    /// Polls in a row whose endpoint did not know `newest`.
    denials: u8,
}

/// What the inspection of one transaction showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// Nothing is left to do with it. `future` is the earliest generation in it that this node
    /// does not know yet.
    Done {
        /// Whether it opened the route, so that nothing is older.
        opened: bool,
        /// See [`Self::Done`].
        future: Option<u64>,
    },
    /// Evidence from it was submitted. Look at it again until that is committed.
    Submitted,
}

/// The two reads behind a scan.
pub(super) trait History {
    /// The transactions before one, or the newest ones, newest first.
    fn page(&mut self, before: Option<&SolanaTransactionId>) -> eyre::Result<Vec<SolanaEntryV1>>;
    /// Inspect one of them.
    fn inspect(&mut self, entry: &SolanaEntryV1) -> eyre::Result<Seen>;
}

impl SolanaCursor {
    /// Inspect new transactions down to the known ones, then older ones. It goes on after the
    /// first of each direction while `more` allows it, and keeps every completed step. The node's
    /// current committee generation is `current`.
    pub(super) fn scan(
        &mut self,
        current: u64,
        mut more: impl FnMut() -> bool,
        history: &mut impl History,
    ) -> eyre::Result<Held> {
        if let Some(pending) = self.deferred.take_if(|p| p.generation <= current) {
            // It was inspected before `older`, so a walk from there covers both.
            self.older = Some(pending.newest);
        }
        match self.follow(&mut more, history) {
            Ok(true) => self.denials = 0,
            Ok(false) => return Ok(None),
            Err(error) => {
                if error.is::<InvalidWatchData>() {
                    self.deny();
                }
                return Err(error);
            }
        }
        match self.go_back(&mut more, history) {
            Ok(held) => Ok(held),
            Err(error) => held(error),
        }
    }

    /// Inspect `entry`. Returns whether it opened the route, or nothing while evidence from it is
    /// outstanding.
    fn inspect(
        &mut self,
        history: &mut impl History,
        entry: &SolanaEntryV1,
    ) -> eyre::Result<Option<bool>> {
        Ok(match history.inspect(entry)? {
            Seen::Done { opened, future } => {
                if let Some(generation) = future {
                    Deferred::record(&mut self.deferred, generation, *entry, |entry| entry.slot);
                }
                Some(opened)
            }
            Seen::Submitted => None,
        })
    }

    /// Walk down to `newest`. Returns whether the poll may go on.
    fn follow(
        &mut self,
        more: &mut impl FnMut() -> bool,
        history: &mut impl History,
    ) -> eyre::Result<bool> {
        loop {
            let page = history.page(self.walk.as_ref().map(|(_, last)| &last.id))?;
            let Some(known) = self.newest else {
                // The first poll. The walk to the past starts at the tip.
                let tip = page
                    .first()
                    .ok_or(InvalidWatchData("a Solana route has no history"))?;
                (self.newest, self.older) = (Some(*tip), Some(*tip));
                return Ok(true);
            };
            for entry in &page {
                if entry.id == known.id {
                    if let Some((first, _)) = self.walk.take() {
                        self.newest = Some(first);
                    }
                    return Ok(true);
                }
                if entry.slot < known.slot {
                    return Err(InvalidWatchData("Solana lacks a known transaction").into());
                }
                if self.inspect(history, entry)?.is_none() {
                    return Ok(false);
                }
                let first = self.walk.map_or(*entry, |(first, _)| first);
                self.walk = Some((first, *entry));
                if !more() {
                    return Ok(true);
                }
            }
            if page.is_empty() {
                return Err(InvalidWatchData("Solana history ends above a known one").into());
            }
        }
    }

    /// Walk down from `older`. Returns what held it, if something did.
    fn go_back(
        &mut self,
        more: &mut impl FnMut() -> bool,
        history: &mut impl History,
    ) -> eyre::Result<Held> {
        while let Some(next) = self.older {
            let page = history.page(Some(&next.id))?;
            let following = page.iter().copied().map(Some).chain([None]);
            for (entry, following) in core::iter::once(next).chain(page.clone()).zip(following) {
                match self.inspect(history, &entry)? {
                    None => {
                        self.older = Some(entry);
                        return Ok(None);
                    }
                    Some(true) => {
                        self.older = None;
                        return Ok(None);
                    }
                    // The last one of a page is read twice, because the next page starts at it.
                    Some(false) => self.older = following.or(Some(entry)),
                }
                if !more() {
                    return Ok(None);
                }
            }
            if page.is_empty() {
                // Only the transaction that opened the route has nothing before it.
                return Ok(Some(
                    InvalidWatchData("the endpoint has no older transactions of a Solana route")
                        .into(),
                ));
            }
        }
        Ok(None)
    }

    /// Count a poll whose endpoint does not know `newest`. After several, one after the other from
    /// different endpoints, the one that named it was wrong, so read again from the tip.
    fn deny(&mut self) {
        self.denials += 1;
        if self.denials >= HISTORY_DENIALS {
            *self = Self::default();
            iroha_logger::warn!(
                health = "sccp_watch_restarted",
                "SCCP Solana watch restarts, because its endpoints deny the history an earlier one served"
            );
        }
    }
}

/// The history of one route, inspected against the State of this node.
struct RouteHistory<'a> {
    client: &'a SolanaClient,
    deployment: SccpSolanaDeploymentV1,
    host: &'a NodeHost,
    work: &'a AllocationBudget,
    control: SccpNativeReadControl<'a>,
}

impl History for RouteHistory<'_> {
    fn page(&mut self, before: Option<&SolanaTransactionId>) -> eyre::Result<Vec<SolanaEntryV1>> {
        check(self.control)?;
        Ok(self.client.history(&self.deployment.route, before)?)
    }

    fn inspect(&mut self, entry: &SolanaEntryV1) -> eyre::Result<Seen> {
        check(self.control)?;
        let mut future = None;
        if !entry.succeeded {
            return Ok(Seen::Done {
                opened: false,
                future,
            });
        }
        let SccpSolanaDeploymentV1 { program, route, .. } = &self.deployment;
        let actions = self.client.route_actions(program, route, &entry.id)?;
        if actions.unread {
            iroha_logger::warn!(
                transaction = %iroha_sccp::solana::address::encode(&entry.id),
                health = "sccp_watch_certificate_unread",
                "SCCP watch cannot put together a Solana certificate that was sent in pieces, because the endpoint does not show all of them. Check this transaction by hand"
            );
        }
        for certificate in actions.certificates {
            let evidence = SubmitSccpForgeryEvidenceV1 {
                qc: certificate.qc,
                header: certificate.header,
                aggregate_signature: certificate.signature,
                anchor: None,
            };
            if !super::inspect(self.host, evidence, self.work, self.control, &mut future)? {
                return Ok(Seen::Submitted);
            }
        }
        Ok(Seen::Done {
            opened: actions.opened,
            future,
        })
    }
}

impl Lane {
    /// Read the committee that the route accepts, then the certificates it took.
    pub(super) fn poll_solana(
        &self,
        client: &SolanaClient,
        deployment: SccpSolanaDeploymentV1,
        current: u64,
        row: &mut Row,
        host: &NodeHost,
        control: SccpNativeReadControl<'_>,
    ) -> eyre::Result<Held> {
        check(control)?;
        if client.genesis_hash()? != SOLANA_MAINNET_GENESIS_HASH {
            return Err(InvalidWatchData("the watch reads another Solana cluster").into());
        }
        check(control)?;
        let route = client
            .route(&deployment.program, &deployment.route)?
            .ok_or(InvalidWatchData("a registered Solana route has no account"))?;
        row.generation = route.committee.generation;
        row.until_ms = route.committee.until_ms;
        let mut history = RouteHistory {
            client,
            deployment,
            host,
            work: &self.work,
            control,
        };
        row.solana.scan(current, catch_up(control), &mut history)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A route whose history is `slots`, oldest first; the oldest transaction opened it.
    struct Fake {
        slots: Vec<u64>,
        /// Transactions of a page.
        page: usize,
        /// The endpoint does not have transactions below this slot.
        pruned: u64,
        /// Slots with a certificate of a later generation.
        future: Option<(u64, u64)>,
        /// A slot whose evidence is outstanding.
        submitted: Option<u64>,
        inspected: Vec<u64>,
    }

    impl Fake {
        fn new(slots: impl IntoIterator<Item = u64>) -> Self {
            Self {
                slots: slots.into_iter().collect(),
                page: 3,
                pruned: 0,
                future: None,
                submitted: None,
                inspected: Vec::new(),
            }
        }

        fn inspected(&mut self) -> Vec<u64> {
            core::mem::take(&mut self.inspected)
        }
    }

    fn entry(slot: u64) -> SolanaEntryV1 {
        let mut id = [0; 64];
        id[..8].copy_from_slice(&slot.to_be_bytes());
        SolanaEntryV1 {
            id,
            slot,
            succeeded: true,
        }
    }

    impl History for Fake {
        fn page(
            &mut self,
            before: Option<&SolanaTransactionId>,
        ) -> eyre::Result<Vec<SolanaEntryV1>> {
            let entries = self.slots.iter().rev().filter(|slot| **slot >= self.pruned);
            Ok(entries
                .map(|slot| entry(*slot))
                .filter(|entry| before.is_none_or(|before| entry.id < *before))
                .take(self.page)
                .collect())
        }

        fn inspect(&mut self, entry: &SolanaEntryV1) -> eyre::Result<Seen> {
            self.inspected.push(entry.slot);
            if self.submitted == Some(entry.slot) {
                return Ok(Seen::Submitted);
            }
            Ok(Seen::Done {
                opened: Some(&entry.slot) == self.slots.first(),
                future: self
                    .future
                    .filter(|(slot, _)| *slot == entry.slot)
                    .map(|(_, generation)| generation),
            })
        }
    }

    /// A cursor that knows the whole history.
    fn known(history: &mut Fake) -> SolanaCursor {
        let mut cursor = SolanaCursor::default();
        let held = cursor.scan(1, || true, history).expect("a scan");
        assert!(held.is_none());
        assert_eq!(cursor.older, None);
        history.inspected.clear();
        cursor
    }

    #[test]
    fn the_first_scan_reads_everything_newest_first() {
        let mut history = Fake::new(1..=8);
        let mut cursor = SolanaCursor::default();
        cursor.scan(1, || true, &mut history).expect("a scan");
        let mut inspected = history.inspected();
        assert!(inspected.is_sorted_by(|a, b| a >= b));
        inspected.dedup();
        assert_eq!(inspected, [8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!((cursor.newest, cursor.older), (Some(entry(8)), None));
        // Nothing new, so nothing is read again.
        cursor.scan(1, || true, &mut history).expect("a scan");
        assert!(history.inspected().is_empty());
    }

    #[test]
    fn a_short_poll_continues_where_it_stopped() {
        let mut history = Fake::new(1..=5);
        let mut cursor = SolanaCursor::default();
        let mut inspected = Vec::new();
        for _ in 0..12 {
            cursor.scan(1, || false, &mut history).expect("a scan");
            inspected.extend(history.inspected());
        }
        inspected.dedup();
        assert_eq!(inspected, [5, 4, 3, 2, 1]);
        assert_eq!(cursor.older, None);

        history.slots.extend(6..=9);
        for _ in 0..5 {
            cursor.scan(1, || false, &mut history).expect("a scan");
        }
        assert_eq!(history.inspected(), [9, 8, 7, 6]);
        assert_eq!((cursor.newest, cursor.walk), (Some(entry(9)), None));
    }

    #[test]
    fn new_transactions_come_before_the_past() {
        let mut history = Fake::new(1..=9);
        let mut cursor = SolanaCursor::default();
        cursor.scan(1, || false, &mut history).expect("a scan");
        history.slots.push(10);
        history.inspected.clear();
        cursor.scan(1, || true, &mut history).expect("a scan");
        assert_eq!(history.inspected()[0], 10);
        assert_eq!((cursor.newest, cursor.older), (Some(entry(10)), None));
    }

    #[test]
    fn outstanding_evidence_is_looked_at_again() {
        let mut history = Fake::new(1..=5);
        let mut cursor = known(&mut history);
        history.slots.extend([6, 7]);
        history.submitted = Some(6);
        for expected in [vec![7, 6], vec![6]] {
            cursor.scan(1, || true, &mut history).expect("a scan");
            assert_eq!(history.inspected(), expected);
        }
        history.submitted = None;
        cursor.scan(1, || true, &mut history).expect("a scan");
        assert_eq!(history.inspected(), [6]);
        assert_eq!(cursor.newest, Some(entry(7)));
    }

    #[test]
    fn a_later_generation_is_checked_again_once_it_is_known() {
        let mut history = Fake::new(1..=5);
        history.future = Some((3, 2));
        let mut cursor = known(&mut history);
        cursor.scan(1, || true, &mut history).expect("a scan");
        assert!(history.inspected().is_empty());
        cursor.scan(2, || true, &mut history).expect("a scan");
        assert_eq!(history.inspected()[0], 3);
        assert_eq!(cursor.older, None);
    }

    #[test]
    fn an_endpoint_without_old_blocks_holds_only_the_past() {
        let mut history = Fake::new(1..=9);
        history.pruned = 6;
        let mut cursor = SolanaCursor::default();
        for _ in 0..2 * HISTORY_DENIALS {
            let held = cursor.scan(1, || true, &mut history).expect("a scan");
            assert!(held.expect("held").is::<InvalidWatchData>());
        }
        assert_eq!(cursor.older, Some(entry(6)));
        history.pruned = 0;
        assert!(
            cursor
                .scan(1, || true, &mut history)
                .expect("a scan")
                .is_none()
        );
        assert_eq!((cursor.newest, cursor.older), (Some(entry(9)), None));
    }

    #[test]
    fn an_invented_tip_is_dropped_after_several_denials() {
        let mut cursor = known(&mut Fake::new([1, 2, 900]));
        let mut honest = Fake::new(1..=4);
        for _ in 0..HISTORY_DENIALS {
            assert_eq!(cursor.newest, Some(entry(900)));
            assert!(cursor.scan(1, || true, &mut honest).is_err());
        }
        assert_eq!(cursor, SolanaCursor::default());
        assert_eq!(known(&mut honest).newest, Some(entry(4)));

        // An endpoint that knows the history ends the count.
        let mut cursor = known(&mut honest);
        assert!(cursor.scan(1, || true, &mut Fake::new(1..=2)).is_err());
        cursor.scan(1, || true, &mut honest).expect("a scan");
        assert_eq!(cursor.denials, 0);
    }
}
