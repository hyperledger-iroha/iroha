//! SR46, own history (§7.4 rule 6, §12.5): a verified signature of the signing key that its
//! safety record does not cover halts the instance before the message is handled.
//!
//! An honest node persists every signature before it sends it (O-PBS) and never rolls its
//! record back (§7.4 record provenance), so its record covers every signature of its key that
//! exists anywhere. A signature it does not cover proves that the record was rolled back (a
//! restored image) or that the key signs on another machine; signing on would let the key
//! equivocate below its real history. Detection is opportunistic: the node checks only what it
//! happens to receive, and a rolled-back node that sees none of its own signatures still counts
//! among the `f` faults (§1 item 3).
//!
//! Scope, so that no honest execution trips it, no peer can trigger it and it adds no work an
//! attacker could multiply:
//!
//! - only the key that signs at the current height `h` (anchored, not abstaining, not awaiting),
//!   because R2 and R6 make a key abstain wherever its lost or newer record may have signed;
//! - only objects of heights `h` and `h + 1` whose configuration is ready, with the object's
//!   epoch, under the committee of the object's height; the record of `h` covers a signature
//!   at `h` exactly as the O-PBS oracle does (proposal, Prepare and timeout at a view `<=` the
//!   recorded one, a Commit at a view `<=` the lock's) and no signature at `h + 1`;
//! - a covered or unsigned object is never verified; the first uncovered claim of a message is
//!   verified once with the non-caching verifier and halts only if it verifies. One that does
//!   not verify is a forgery (an honest peer sends and relays only verified signatures), so
//!   the message is dropped without further work: the check costs at most one verification per
//!   message and spares the handler's own. Forged bits, bad aggregates and replays of genuine
//!   covered signatures never halt;
//! - a proposal is checked for its own signature only: its justification travels as a TC on
//!   its own, and dropping a signed proposal would lose the evidence of its defects;
//! - probe echoes and RS16 artefacts carry no sign-once obligation and are exempt.
// TODO(U4): distinguish the public halt reason across telemetry and SDKs (roadmap N1).

use super::Core;
use crate::{
    api::{HaltReason, LocalFault, SigningKind},
    message::{
        Proposal, Qc, Status, SyncResponse, TimeoutCert, TimeoutVote, Vote, VoteKind, WireMessage,
    },
    safety::SafetyRecord,
    types::{EpochId, HeightConfig, ValidatorIndex},
};

/// One signature of the signing key claimed by a message: what it signed and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Own {
    kind: SigningKind,
    height: u64,
    view: u64,
}

/// The first claim of the signing key's signature that its record does not cover in a
/// message, after its one verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    /// The signature verifies: the record contradicts the key's real history.
    Verified(Own),
    /// It does not verify: the message is a forgery.
    Forged,
}

impl Core {
    /// SR46 over a `Status` before it is handled (its probe echo is exempt): `true` (the
    /// message is dropped) when it claims a signature of the signing key that `Core.safety`
    /// does not cover; if that signature verifies, the instance has halted.
    pub(super) fn status_contradicts_record(&mut self, status: &Status) -> bool {
        let claim = (self.history_record()).and_then(|record| self.status_claim(record, status));
        self.act_on_claim(claim)
    }

    /// SR46 over a sync response before it is handled, as [`Self::status_contradicts_record`].
    pub(super) fn sync_contradicts_record(&mut self, response: &SyncResponse) -> bool {
        let claim = (self.history_record()).and_then(|record| self.sync_claim(record, response));
        self.act_on_claim(claim)
    }

    /// SR46 over a round message before rules 3-4 dispatch it, as
    /// [`Self::status_contradicts_record`].
    pub(super) fn round_contradicts_record(&mut self, msg: &WireMessage) -> bool {
        let claim = self.history_record().and_then(|record| match msg {
            WireMessage::Proposal(carrier) => self.proposal_claim(record, &carrier.proposal),
            WireMessage::Vote(vote) => self.vote_claim(record, vote),
            WireMessage::Qc(qc) => self.qc_claim(record, qc),
            WireMessage::Timeout(timeout) => self.timeout_claim(record, timeout),
            WireMessage::Tc(tc) => self.tc_claim(record, tc),
            // Service messages and RS16 artefacts never reach this dispatch.
            _ => None,
        });
        self.act_on_claim(claim)
    }

    /// The record SR46 checks: that of the key signing at the current height, while the
    /// instance runs.
    fn history_record(&self) -> Option<&SafetyRecord> {
        if self.halted.is_some() {
            return None;
        }
        self.signer()?;
        self.safety.as_ref()
    }

    /// Drop a message with an uncovered claim (`true`); for a verified one, first report
    /// `LocalFault::RecordContradicted` and halt with `SafetyRecordInconsistent`.
    fn act_on_claim(&mut self, claim: Option<Claim>) -> bool {
        let own = match claim {
            None => return false,
            // MS85b: a message with a forged own claim is handed to its handler.
            Some(Claim::Forged) => return !cfg!(sumeragi_mutation = "MS85b"),
            Some(Claim::Verified(own)) => own,
        };
        // MS85: a verified own signature the record does not cover is ignored.
        if cfg!(sumeragi_mutation = "MS85") {
            return false;
        }
        self.local_fault(LocalFault::RecordContradicted {
            kind: own.kind,
            height: own.height,
            view: own.view,
        });
        self.halt(HaltReason::SafetyRecordInconsistent);
        true
    }

    /// The configuration of an object of height `height` and epoch `epoch` that SR46 checks,
    /// and the signing key's index in its committee: heights `h` and `h + 1` only.
    fn history_config(
        &self,
        record: &SafetyRecord,
        height: u64,
        epoch: &EpochId,
    ) -> Option<(&HeightConfig, ValidatorIndex)> {
        if height != self.height && height != self.height.checked_add(1)? {
            return None;
        }
        let config = self.config(height)?;
        if &config.epoch.id != epoch || !config.epoch.contains(height) {
            return None;
        }
        let index = config.committee.index_of(&record.key)?;
        Some((config, index))
    }

    fn qc_claim(&self, record: &SafetyRecord, qc: &Qc) -> Option<Claim> {
        let (config, index) = self.history_config(record, qc.height, &qc.epoch)?;
        let own = Own {
            kind: vote_kind(qc.kind),
            height: qc.height,
            view: qc.view,
        };
        (qc.signers.get(index) && !record_covers(record, &qc.epoch, own))
            .then(|| verified(own, self.verifier(config).verify_qc(qc).is_ok()))
    }

    fn tc_claim(&self, record: &SafetyRecord, tc: &TimeoutCert) -> Option<Claim> {
        let entry =
            self.history_config(record, tc.height, &tc.epoch)
                .and_then(|(config, index)| {
                    let own = Own {
                        kind: SigningKind::Timeout,
                        height: tc.height,
                        view: tc.view,
                    };
                    (tc.entries.iter().any(|entry| entry.signer == index)
                        && !record_covers(record, &tc.epoch, own))
                    .then(|| {
                        let ok = self
                            .verifier(config)
                            .verify_tc_timeout_signatures(tc)
                            .is_ok();
                        verified(own, ok)
                    })
                });
        entry.or_else(|| {
            tc.high_pqc
                .as_ref()
                .and_then(|qc| self.qc_claim(record, qc))
        })
    }

    fn vote_claim(&self, record: &SafetyRecord, vote: &Vote) -> Option<Claim> {
        let (config, index) = self.history_config(record, vote.height, &vote.epoch)?;
        let own = Own {
            kind: vote_kind(vote.kind),
            height: vote.height,
            view: vote.view,
        };
        (vote.signer == index && !record_covers(record, &vote.epoch, own))
            .then(|| verified(own, self.verifier(config).verify_vote(vote).is_ok()))
    }

    fn timeout_claim(&self, record: &SafetyRecord, timeout: &TimeoutVote) -> Option<Claim> {
        let signed = self
            .history_config(record, timeout.height, &timeout.epoch)
            .and_then(|(config, index)| {
                let own = Own {
                    kind: SigningKind::Timeout,
                    height: timeout.height,
                    view: timeout.view,
                };
                (timeout.signer == index && !record_covers(record, &timeout.epoch, own)).then(
                    || {
                        let ok = self
                            .verifier(config)
                            .verify_timeout_signature(timeout)
                            .is_ok();
                        verified(own, ok)
                    },
                )
            });
        signed.or_else(|| {
            timeout
                .high_pqc
                .as_ref()
                .and_then(|qc| self.qc_claim(record, qc))
        })
    }

    /// A proposal's own signature, at the current height only, where the leader schedule
    /// `L(h, v)` is this core's.
    fn proposal_claim(&self, record: &SafetyRecord, p: &Proposal) -> Option<Claim> {
        if p.height != self.height {
            return None;
        }
        let (config, index) = self.history_config(record, p.height, &p.header.epoch)?;
        let own = Own {
            kind: SigningKind::Proposal,
            height: p.height,
            view: p.view,
        };
        let leader = self.topo.leader(p.view);
        (leader == index && !record_covers(record, &p.header.epoch, own)).then(|| {
            let ok = self
                .verifier(config)
                .verify_proposal_signature(leader, p)
                .is_ok();
            verified(own, ok)
        })
    }

    /// `Status` certificates; its probe echo is exempt.
    fn status_claim(&self, record: &SafetyRecord, status: &Status) -> Option<Claim> {
        [&status.committed_qc, &status.high_pqc]
            .into_iter()
            .flatten()
            .find_map(|qc| self.qc_claim(record, qc))
            .or_else(|| {
                status
                    .high_tc
                    .as_ref()
                    .and_then(|tc| self.tc_claim(record, tc))
            })
    }

    /// The `CommitQC`s of a sync response at heights `h` and `h + 1`.
    fn sync_claim(&self, record: &SafetyRecord, response: &SyncResponse) -> Option<Claim> {
        response
            .blocks
            .iter()
            .map(|entry| &entry.commit_qc)
            .filter(|qc| qc.height == self.height || Some(qc.height) == self.height.checked_add(1))
            .find_map(|qc| self.qc_claim(record, qc))
    }
}

/// The result of the one verification of an uncovered claim.
fn verified(own: Own, ok: bool) -> Claim {
    if ok {
        Claim::Verified(own)
    } else {
        Claim::Forged
    }
}

/// Whether the record covers a signature of `kind` at `(height, view)` (the O-PBS rule of
/// the simulator's oracle): a record of a higher height covers everything below it; at
/// its own height, with its epoch, the recorded view must be at least `view`.
fn record_covers(record: &SafetyRecord, epoch: &EpochId, own: Own) -> bool {
    if record.height != own.height {
        return record.height > own.height;
    }
    if &record.epoch != epoch {
        return false;
    }
    match own.kind {
        SigningKind::Proposal => record.proposal.as_ref().is_some_and(|p| p.view >= own.view),
        SigningKind::Prepare => record.prepare.as_ref().is_some_and(|v| v.view >= own.view),
        SigningKind::Commit => record.lock.as_ref().is_some_and(|q| q.view >= own.view),
        SigningKind::Timeout => record.timeout.as_ref().is_some_and(|t| t.view >= own.view),
        SigningKind::Echo | SigningKind::PayloadManifest | SigningKind::PayloadRow => true,
    }
}

/// The signing kind of a vote. The helpers are free functions: the formal translators resolve
/// every `Core` callee to a method that takes the core (`scripts/formal`).
fn vote_kind(kind: VoteKind) -> SigningKind {
    match kind {
        VoteKind::Prepare => SigningKind::Prepare,
        VoteKind::Commit => SigningKind::Commit,
    }
}
