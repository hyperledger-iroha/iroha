//! Bounded recovery of a delayed Prepare quorum (§7.4, F40).
//! The first collector starts at an acknowledged local vote or a verified R4 record.
//! A newer acknowledged vote can seed a separate collector with the same capacity.
//! Within each view, the local vote precedes all verified peer votes.
//! Replay never signs, unlocks, accepts a certificate, or releases a body.

use super::Core;
use crate::{
    crypto::form_qc,
    message::{Vote, VoteKind, WireMessage},
    safety::{RecordedVote, SafetyRecord},
};

#[derive(Default)]
pub(super) struct PrepareReplay {
    // Filtering by view yields at most two collectors. The first entry of
    // each is the exact local vote. Only its own peers can complete it.
    pub(super) votes: Vec<Vote>,
    requested: bool,
    relay_next: bool,
}

impl Core {
    /// Preserve the first acknowledged Prepare in a later reservation's durable write.
    /// Bind it at dispatch because the successor may already be queued when the
    /// first write completes. Only the local seed can supply this evidence.
    pub fn retain_first_prepare(&self, record: &mut SafetyRecord) {
        let Some(first) = self.prepare_replay.votes.first() else {
            return;
        };
        let Some(me) = self.signer() else {
            return;
        };
        if cfg!(sumeragi_mutation = "ML39")
            || self.halted.is_some()
            || self.high_pqc.is_some()
            || record.lock.is_some()
            || record.first_prepare.is_some()
            || record.instance != self.instance
            || record.epoch != self.cfg.epoch.id
            || record.height != self.height
            || self.key_of_slot(me.slot) != Some(&record.key)
            || first.kind != VoteKind::Prepare
            || first.signer != me.index
            || first.instance != record.instance
            || first.epoch != record.epoch
            || first.height != record.height
            || record.prepare.is_none_or(|last| first.view >= last.view)
        {
            return;
        }
        record.first_prepare = Some((
            RecordedVote {
                view: first.view,
                block_hash: first.block_hash,
                result: first.result,
            },
            first.sig.clone(),
        ));
    }

    /// Copy the exact successfully signed local Prepare when dispatching
    /// its safety write. The driver may acknowledge it only after this very
    /// write succeeds. A live dispatch cannot revive an expired vote.
    pub fn dispatched_prepare(&self, record: &SafetyRecord) -> Option<Vote> {
        let me = self.signer()?;
        if self.halted.is_some()
            || self.high_pqc.is_some()
            || record.instance != self.instance
            || record.epoch != self.cfg.epoch.id
            || record.height != self.height
            || self.key_of_slot(me.slot) != Some(&record.key)
        {
            return None;
        }
        let prepared = record.prepare?;
        if self
            .prepare_replay
            .votes
            .iter()
            .any(|v| v.view >= prepared.view)
        {
            return None;
        }
        let vote = self.votes.get(VoteKind::Prepare, prepared.view, me.index)?;
        (vote.value() == (prepared.block_hash, prepared.result)
            && &vote.sig == record.prepare_signature.as_ref()?)
        .then(|| vote.clone())
    }

    /// Acknowledge precisely the successful dispatched write, never a
    /// replacement watermark or an inferred signature. Ignore a late reply
    /// if the normal pool no longer contains these exact bytes.
    pub fn acknowledge_prepare(&mut self, vote: Vote) {
        if self.halted.is_some()
            || self.high_pqc.is_some()
            || vote.kind != VoteKind::Prepare
            || vote.height != self.height
            || vote.instance != self.instance
            || vote.epoch != self.cfg.epoch.id
            || self.signer().map(|me| me.index) != Some(vote.signer)
            || self.votes.get(vote.kind, vote.view, vote.signer) != Some(&vote)
        {
            return;
        }
        let capacity = crate::api::prepare_replay_slots(self.n());
        let votes = &mut self.prepare_replay.votes;
        let Some(first_view) = votes.first().map(|vote| vote.view) else {
            *votes = Vec::with_capacity(capacity);
            votes.push(vote);
            return;
        };
        // Replacing the newer vote retires all its peer signatures as well.
        // Preserve the entire first collector, including its received votes.
        // ML41 omits the newer collector, including its local vote for restarted peers.
        if self.cfg.committee.f() == 0
            || cfg!(sumeragi_mutation = "ML41")
            || votes.iter().any(|v| v.view >= vote.view)
        {
            return;
        }
        votes.retain(|v| v.view == first_view);
        votes.push(vote);
    }

    /// An admission refusal may request retransmission. It conveys no
    /// information about certificates, signing authority or release.
    pub fn request_prepare_replay(&mut self) {
        if !self.prepare_replay.votes.is_empty() {
            self.prepare_replay.requested = true;
        }
    }

    pub(super) fn retire_prepare_replay(&mut self) {
        if let Some(own) = self.prepare_replay.votes.first()
            && (self.halted.is_some()
                || self.high_pqc.is_some()
                || own.height != self.height
                || own.epoch != self.cfg.epoch.id
                || self.signer().map(|me| me.index) != Some(own.signer))
        {
            self.prepare_replay = PrepareReplay::default();
        }
    }

    /// The replay pool is disjoint from live routing and stage decisions.
    /// Only an old vote for our exact retained candidate can occupy a slot.
    pub(super) fn receive_prepare_replay(&mut self, message: &WireMessage) {
        let WireMessage::Vote(vote) = message else {
            return;
        };
        let votes = &self.prepare_replay.votes;
        let Some(first) = votes.first() else {
            return;
        };
        if vote.kind != VoteKind::Prepare
            || vote.height != self.height
            || vote.view.saturating_add(1) >= self.view
        {
            return;
        }
        let mut collector = votes.iter().filter(|v| v.view == vote.view);
        let Some(own) = collector.clone().next() else {
            return;
        };
        if vote.value() != own.value()
            || collector.clone().count() >= self.cfg.committee.q()
            || collector.any(|prior| prior.signer == vote.signer)
            || self.verifier(&self.cfg).verify_vote(vote).is_err()
        {
            return;
        }
        // ML38 keeps the original relay and request but drops its validated
        // peer votes. Split first views can then stall despite a common latest quorum.
        if cfg!(sumeragi_mutation = "ML38") && vote.view != first.view {
            self.prepare_replay.requested = true;
            return;
        }
        self.prepare_replay.votes.push(vote.clone());
        self.prepare_replay.requested = true;
    }

    /// At most one message per rebroadcast opportunity. The resulting QC
    /// travels as an ordinary wire QC and has no privileged local path.
    pub(super) fn replay_prepare(&mut self) {
        self.retire_prepare_replay();
        let Some(own) = self.prepare_replay.votes.first() else {
            return;
        };
        if !self.prepare_replay.requested || own.view.saturating_add(1) >= self.view {
            return;
        }
        let pool = &self.prepare_replay.votes;
        let q = self.cfg.committee.q();
        let relay = pool
            .iter()
            .find(|v| v.view != own.view)
            .filter(|v| v.view.saturating_add(1) < self.view);
        // Prefer the first exact quorum. If the first views were split, the
        // latest stable view can still finish without a validator restart.
        let complete = std::iter::once(own)
            .chain(relay)
            .find(|candidate| pool.iter().filter(|v| v.view == candidate.view).count() == q);
        let message = if let Some(candidate) = complete {
            let collector = pool.iter().filter(|v| v.view == candidate.view);
            let mut votes = Vec::with_capacity(q);
            votes.extend(collector);
            let qc = match form_qc(&*self.crypto, self.n(), &votes) {
                Ok(qc) => qc,
                Err(crate::crypto::FormError::AggregationFailed(error)) => {
                    self.local_fault(crate::api::LocalFault::AggregationFailed {
                        kind: crate::api::CertificateKind::Prepare,
                        height: candidate.height,
                        view: candidate.view,
                        error,
                    });
                    return;
                }
                Err(_) => return,
            };
            if self.verifier(&self.cfg).verify_qc(&qc).is_err() {
                return;
            }
            WireMessage::Qc(qc)
        } else if let Some(relay) = relay {
            // One message per opportunity, alternating while both are old.
            let send = if self.prepare_replay.relay_next {
                relay
            } else {
                own
            };
            self.prepare_replay.relay_next = !self.prepare_replay.relay_next;
            WireMessage::Vote(send.clone())
        } else {
            WireMessage::Vote(own.clone())
        };
        self.broadcast(self.members_except_me(), message);
    }
}

impl Core {
    /// Retain only the previously persisted vote after restart validation.
    pub(super) fn recover_prepare(
        &mut self,
        parent: u64,
        actions: &[crate::api::Action],
        stored: &[(u64, crate::types::Hash32, u64)],
    ) {
        // Only the original R4 state may seed this slot. A re-committed or
        // advanced tip needs its own catch-up. No live safety write can be
        // mistaken for a record read from the durable store.
        if self.tip.height != parent
            || Some(self.height) != parent.checked_add(1)
            || actions
                .iter()
                .any(|action| matches!(action, crate::api::Action::PersistSafety(_)))
        {
            return;
        }
        let Some(record) = self.safety.as_ref() else {
            return;
        };
        let first = record
            .first_prepare
            .clone()
            .filter(|_| !cfg!(sumeragi_mutation = "ML40"));
        let last = record.prepare.zip(record.prepare_signature.clone());
        let capacity = crate::api::prepare_replay_slots(self.n());
        for (prepared, sig) in [first, last].into_iter().flatten() {
            if let Some(vote) = self.stored_prepare(stored, prepared, sig) {
                if self.prepare_replay.votes.is_empty() {
                    self.prepare_replay.votes = Vec::with_capacity(capacity);
                }
                self.prepare_replay.votes.push(vote);
                if self.cfg.committee.f() == 0 {
                    break;
                }
            }
        }
    }

    /// R1 and R4 checked the exact record, parent, epoch and retained certificates.
    /// Each seed separately requires its original body and signing context.
    fn stored_prepare(
        &self,
        stored: &[(u64, crate::types::Hash32, u64)],
        prepared: RecordedVote,
        sig: crate::types::Signature,
    ) -> Option<Vote> {
        let me = self.signer()?;
        let record = self.safety.as_ref()?;
        if self.halted.is_some()
            || self.high_pqc.is_some()
            || record.lock.is_some()
            || record
                .high_tc
                .as_ref()
                .is_some_and(|tc| tc.high_pqc.is_some())
            || record
                .timeout
                .as_ref()
                .is_some_and(|t| t.high_pqc.is_some())
            || record
                .proposal
                .as_ref()
                .and_then(|p| p.justify.as_ref())
                .is_some_and(|tc| tc.high_pqc.is_some())
            || record.instance != self.instance
            || record.epoch != self.cfg.epoch.id
            || record.height != self.height
            || self.key_of_slot(me.slot) != Some(&record.key)
            || !stored.iter().any(|&(height, hash, len)| {
                height == record.height && hash == prepared.block_hash && len != 0
            })
        {
            return None;
        }
        let vote = Vote {
            kind: VoteKind::Prepare,
            instance: record.instance,
            epoch: record.epoch,
            height: record.height,
            view: prepared.view,
            block_hash: prepared.block_hash,
            result: prepared.result,
            signer: me.index,
            sig,
        };
        self.verifier(&self.cfg).verify_vote(&vote).ok()?;
        Some(vote)
    }
}
