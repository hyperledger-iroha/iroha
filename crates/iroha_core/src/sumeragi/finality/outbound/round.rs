//! Collects `q` shares for every final height of this node, apart from network and State.
//!
//! A share goes out once, when its block is final here. Whatever is missing is asked for again
//! by time until the height is settled, so an idle chain completes its last block too. A height
//! that cannot be read or certified is tried again later and never holds up another one.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    MAX_BATCH, OutboundBlockV1, OutboundErrorV1, OutboundHeightV1, OutboundShareV1,
    OutboundSignerV1, OutboundStoreV1, Result, SIGNATURE_LEN, SettledV1, read_final,
    signer::MAX_OPEN,
    wire::{MAX_ITEMS, MessageV1},
};
use crate::state::StateReadOnly;

/// First and longest pause between two requests for missing heights.
const FIRST_PAUSE: Duration = Duration::from_millis(250);
const LONGEST_PAUSE: Duration = Duration::from_secs(5);
/// Pause before a height that could not be read is read again.
const REFUSED_PAUSE: Duration = Duration::from_secs(10);
/// So many heights may be unreadable at once. With more, the fault is not in single blocks.
const MAX_REFUSED: usize = MAX_BATCH;

type Reader<'r> = dyn FnMut(u64, u64) -> core::result::Result<Vec<OutboundHeightV1>, (OutboundErrorV1, bool)>
    + 'r;

struct Pending {
    block: Box<OutboundBlockV1>,
    own: Option<OutboundShareV1>,
    /// Checked signatures by position.
    shares: BTreeMap<u8, [u8; SIGNATURE_LEN]>,
}

/// What a packet of a peer was worth.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Received {
    /// Nothing wrong; these packets answer it.
    Answer(Vec<MessageV1>),
    /// It held a share or an aggregate that this node's own block refuses.
    Wrong,
}

/// The unsettled final heights of this node and their shares.
pub(super) struct Round {
    store: Arc<OutboundStoreV1>,
    signer: Option<OutboundSignerV1>,
    pending: BTreeMap<u64, Pending>,
    /// Every height up to this one is settled, pending or refused.
    loaded: u64,
    /// Heights that could not be read, with the time of the next attempt.
    refused: BTreeMap<u64, Instant>,
    /// The next request starts at the first pending height from here on.
    ask_from: u64,
    ask_at: Instant,
    pause: Duration,
}

impl Round {
    pub(super) fn new(
        store: Arc<OutboundStoreV1>,
        signer: Option<OutboundSignerV1>,
        now: Instant,
    ) -> Result<Self> {
        let loaded = store.complete()?;
        Ok(Self {
            store,
            signer,
            pending: BTreeMap::new(),
            loaded,
            refused: BTreeMap::new(),
            ask_from: 0,
            ask_at: now + FIRST_PAUSE,
            pause: FIRST_PAUSE,
        })
    }

    /// Sign with `signer` from now on, or not at all; collecting goes on either way.
    pub(super) fn set_signer(&mut self, signer: Option<OutboundSignerV1>) {
        self.signer = signer;
    }

    /// Whether this round signs.
    pub(super) const fn signs(&self) -> bool {
        self.signer.is_some()
    }

    /// Whether [`Self::load`] has something to read at this committed height.
    pub(super) fn may_load(&self, committed: usize, now: Instant) -> Result<bool> {
        Ok(self.pending.len() < MAX_OPEN
            && (self.loaded < u64::try_from(committed).unwrap_or(u64::MAX)
                || self.again(now)?.is_some()))
    }

    // One height to read again: a refused one whose time has come, or one whose stored
    // certificate is damaged and that is not pending yet.
    fn again(&self, now: Instant) -> Result<Option<u64>> {
        let due = self.refused.iter().find(|(_, at)| **at <= now);
        if let Some((height, _)) = due {
            return Ok(Some(*height));
        }
        Ok(self.store.damaged()?.filter(|height| {
            !self.pending.contains_key(height) && !self.refused.contains_key(height)
        }))
    }

    /// Read the next final heights. Returns whether more may follow at once.
    pub(super) fn load(
        &mut self,
        view: &impl StateReadOnly,
        now: Instant,
        ready: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let durable = view
            .kura()
            .exact_durable_blocks_count()
            .map_err(|_| OutboundErrorV1::Source("durable height is unreadable"))?;
        let tip = u64::try_from(view.height().min(durable)).unwrap_or(u64::MAX);
        self.load_from(tip, now, &mut |first, last| {
            read_final(view, first, last, ready).map_err(|error| (error, ready()))
        })
    }

    // `read` gives the final heights of a range, or the error and whether the node still runs.
    fn load_from(&mut self, tip: u64, now: Instant, read: &mut Reader<'_>) -> Result<bool> {
        if self.pending.len() >= MAX_OPEN {
            return Ok(false);
        }
        if let Some(height) = self.again(now)? {
            self.take(height, height, now, read)?;
            return Ok(true);
        }
        let first = self.loaded + 1;
        if first > tip {
            return Ok(false);
        }
        let last = tip.min(first + (MAX_BATCH as u64 - 1));
        self.take(first, last, now, read)?;
        self.loaded = last;
        Ok(last < tip)
    }

    // Admit a range. If it cannot be read, each of its heights is read alone, so that only the
    // bad ones are refused.
    fn take(&mut self, first: u64, last: u64, now: Instant, read: &mut Reader<'_>) -> Result<()> {
        match read(first, last) {
            Ok(heights) => {
                self.admit(heights, now)?;
                self.refused
                    .retain(|height, _| !(first..=last).contains(height));
                Ok(())
            }
            Err((error, runs)) if !runs || !error.is_of_the_block() => Err(error),
            Err((error, _)) if cfg!(all(test, sumeragi_core_mutation = "HC1158")) => Err(error),
            Err((error, _)) if first == last => {
                if self.refused.len() >= MAX_REFUSED && !self.refused.contains_key(&first) {
                    return Err(error);
                }
                iroha_logger::warn!(height = first, %error, "no SCCP certificate for this block yet");
                self.refused.insert(first, now + REFUSED_PAUSE);
                Ok(())
            }
            Err(_) => (first..=last).try_for_each(|height| self.take(height, height, now, read)),
        }
    }

    fn admit(&mut self, heights: Vec<OutboundHeightV1>, now: Instant) -> Result<()> {
        let mut exempt = Vec::new();
        for height in heights {
            match height {
                OutboundHeightV1::Exempt(height) => exempt.push(SettledV1::Exempt(height)),
                OutboundHeightV1::Final(block) => {
                    if !self.store.is_settled(block.height())? {
                        self.ask_soon(now);
                        self.pending.insert(
                            block.height(),
                            Pending {
                                block,
                                own: None,
                                shares: BTreeMap::new(),
                            },
                        );
                    }
                }
            }
        }
        self.store.settle(&exempt)
    }

    /// Sign the pending blocks that this seat has not signed yet and may sign.
    pub(super) fn sign(&mut self) -> Result<Vec<MessageV1>> {
        let Some(signer) = &self.signer else {
            return Ok(Vec::new());
        };
        let mut blocks = Vec::new();
        for pending in self.pending.values() {
            if pending.own.is_none()
                && blocks.len() < MAX_BATCH
                && pending.block.keys().contains(signer.key())
                && signer.admits(pending.block.height())?
            {
                blocks.push(&*pending.block);
            }
        }
        if blocks.is_empty() {
            return Ok(Vec::new());
        }
        let shares = signer.sign(&|height| self.store.is_settled(height), &blocks)?;
        for share in &shares {
            if let Some(pending) = self.pending.get_mut(&share.height) {
                pending.own = Some(*share);
                pending.shares.insert(share.position, share.signature);
            }
        }
        Ok(packets(&shares, MessageV1::Shares))
    }

    /// Take one packet of a peer.
    pub(super) fn receive(&mut self, message: MessageV1) -> Result<Received> {
        match message {
            MessageV1::Shares(shares) => {
                for share in shares {
                    let Some(pending) = self.pending.get_mut(&share.height) else {
                        continue;
                    };
                    if pending.shares.contains_key(&share.position) {
                        continue;
                    }
                    if !pending.block.accepts(&share) {
                        return Ok(Received::Wrong);
                    }
                    pending.shares.insert(share.position, share.signature);
                }
                Ok(Received::Answer(Vec::new()))
            }
            MessageV1::Aggregates(aggregates) => {
                let mut settled = Vec::new();
                let mut wrong = false;
                for aggregate in aggregates {
                    let Some(pending) = self.pending.get(&aggregate.height) else {
                        continue;
                    };
                    match pending.block.check(aggregate) {
                        Ok(checked) => settled.push(SettledV1::Certified(checked)),
                        Err(_) => {
                            wrong = true;
                            break;
                        }
                    }
                }
                self.settle(&settled)?;
                Ok(if wrong {
                    Received::Wrong
                } else {
                    Received::Answer(Vec::new())
                })
            }
            MessageV1::Want { from, count } => {
                let (mut aggregates, mut shares) = (Vec::new(), Vec::new());
                for height in from..from.saturating_add(count.into()) {
                    if let Some(aggregate) = self.store.aggregate(height)? {
                        aggregates.push(aggregate);
                    } else if let Some(own) = self
                        .pending
                        .get(&height)
                        .and_then(|pending| pending.own.as_ref())
                    {
                        shares.push(*own);
                    }
                }
                let mut answer = packets(&aggregates, MessageV1::Aggregates);
                answer.extend(packets(&shares, MessageV1::Shares));
                Ok(Received::Answer(answer))
            }
        }
    }

    /// Settle every pending height that has its quorum. Returns how many.
    pub(super) fn finish(&mut self) -> Result<usize> {
        let mut settled = Vec::new();
        for (height, pending) in &mut self.pending {
            match pending.block.aggregate(&pending.shares) {
                Ok(Some(aggregate)) => settled.push(SettledV1::Certified(aggregate)),
                Ok(None) => {}
                Err(error) if cfg!(all(test, sumeragi_core_mutation = "HC1159")) => {
                    return Err(error);
                }
                // Each share was good alone. Collect this height anew, and go on with the next.
                Err(error) => {
                    iroha_logger::error!(height, %error, "the SCCP shares of this block make no certificate");
                    pending.shares.clear();
                    if let Some(own) = &pending.own {
                        pending.shares.insert(own.position, own.signature);
                    }
                }
            }
        }
        self.settle(&settled)?;
        Ok(settled.len())
    }

    fn settle(&mut self, settled: &[SettledV1]) -> Result<()> {
        if settled.is_empty() {
            return Ok(());
        }
        self.store.settle(settled)?;
        for settled in settled {
            self.pending.remove(&settled.height());
        }
        // The peers answer: no reason to wait longer for the rest.
        self.pause = FIRST_PAUSE;
        Ok(())
    }

    /// The request for the next missing heights, when its time has come.
    ///
    /// Successive requests walk over all pending heights, so that one height which nobody can
    /// complete does not hide the later ones.
    pub(super) fn ask(&mut self, now: Instant) -> Option<MessageV1> {
        if now < self.ask_at || self.pending.is_empty() {
            return None;
        }
        let from = *self
            .pending
            .range(self.ask_from..)
            .next()
            .or_else(|| self.pending.first_key_value())?
            .0;
        let end = from.saturating_add(MAX_BATCH as u64);
        let last = *self.pending.range(from..end).next_back()?.0;
        self.ask_from = end;
        self.ask_at = now + self.pause;
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        Some(MessageV1::Want {
            from,
            count: u8::try_from(last - from + 1).ok()?,
        })
    }

    fn ask_soon(&mut self, now: Instant) {
        let soon = now + FIRST_PAUSE;
        self.pause = FIRST_PAUSE;
        // The first missing height gives its shares time to arrive; later ones never put a
        // request off.
        self.ask_at = if self.pending.is_empty() {
            soon
        } else {
            self.ask_at.min(soon)
        };
    }

    /// Heights that wait for their certificate.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.pending.len()
    }

    /// Final heights up to `committed` without a certificate that are not known to need none.
    pub(super) fn missing(&self, committed: usize) -> usize {
        let unread = committed.saturating_sub(usize::try_from(self.loaded).unwrap_or(usize::MAX));
        self.pending.len() + self.refused.len() + unread
    }
}

fn packets<T: Clone>(items: &[T], packet: fn(Vec<T>) -> MessageV1) -> Vec<MessageV1> {
    items
        .chunks(MAX_ITEMS)
        .map(|items| packet(items.to_vec()))
        .collect()
}

#[cfg(test)]
mod tests;
