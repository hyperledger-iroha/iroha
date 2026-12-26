//! Read a complete ballot interval from the original signed genesis and its certified successors.

use std::sync::Arc;

use crate::{
    board::BallotBoardV1,
    context::ScopedBallotContextV1,
    corpus::{ClosureAnchorsV1, closing_ms_v1},
    replay::{
        FullVerificationRequestV1, FullVerificationV1, RecordedBallotResultV1, ReplayBallotV1,
        ReplayBlockV1, ReplaySourceErrorV1, verify_board_interval,
    },
};
use iroha_data_model::{
    block::{
        consensus::SumeragiRootScope,
        execution_output::{
            ExecutionOutputV1, TransactionRejectionRef, TransactionResultRef,
            governance_start_row_count_v1,
        },
    },
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::{
            AnonymousBallotCodecErrorV1, BallotContextErrorV1, Digest512,
            GovernanceBlockStartEventV1 as Event, GovernanceLifecycleItemV1 as Item,
            GovernanceOutputAnchorV1 as Anchor, LifecycleAppliedV1, LifecycleBoardDigestV1,
            SealedCredentialListBytesV1, SealedCredentialListPublishedV1,
            checked_anonymous_body_instance_id_v1, digests::board_record_digest_v1,
        },
        types::DeliberationPhaseV1,
    },
    sumeragi_finality::{
        FinalityReadError, SumeragiFinalityProof, SumeragiFinalityVerifier, VerifiedSumeragiBlock,
    },
    transaction::{TransactionEntrypoint, TransactionResult, error::TransactionRejectionReason},
};

/// Why the authenticated reader could not supply the complete interval to the ballot reducer.
#[derive(Debug, thiserror::Error)]
pub enum FinalizedIntervalErrorV1 {
    /// A requested full certificate and its execution were unavailable.
    #[error(transparent)]
    Source(#[from] ReplaySourceErrorV1),
    /// The original verifier rejected the next proof or could not complete its checks.
    #[error(transparent)]
    Finality(#[from] FinalityReadError),
    /// Authenticated inputs, results or governance rows disagree with the requested evidence.
    #[error("ballot history at height {height}: {reason}")]
    Evidence {
        /// Height of the first inconsistent or missing row.
        height: u64,
        /// The failed source or anchor check.
        reason: &'static str,
    },
    /// Rebuilding the claimed seal failed. Local decode refusals retain their original cause.
    #[error(transparent)]
    Context(#[from] BallotContextErrorV1),
    /// A digest of the claimed board could not be computed.
    #[error(transparent)]
    BoardDigest(#[from] AnonymousBallotCodecErrorV1),
    /// Local storage for one block's ballots could not be reserved.
    #[error(transparent)]
    Allocation(#[from] std::collections::TryReserveError),
}

fn evidence(height: u64, reason: &'static str) -> FinalizedIntervalErrorV1 {
    FinalizedIntervalErrorV1::Evidence { height, reason }
}

/// The closed board is a claim. Each digest is computed from its exact projection at the
/// corresponding item, before that block's Network inputs execute. The pass authenticates
/// the projections independently of the replay that checks the accepted entries.
struct BoardTrace {
    sealed: Digest512,
    reflection: Digest512,
    opened: Digest512,
    closed: Digest512,
    opening_at_ms: u64,
    reflected: bool,
}

impl BoardTrace {
    fn from_board(
        board: &BallotBoardV1,
        seal_height: u64,
    ) -> Result<Self, FinalizedIntervalErrorV1> {
        let mut record = board.record();
        let closed = board_record_digest_v1(&record)?;
        record.closure = None;
        record.entries.clear();
        record.casting_clock = None;
        let opened = board_record_digest_v1(&record)?;
        record.opening = None;
        let reflection = board_record_digest_v1(&record)?;
        let opening_at_ms = record
            .opening_at_ms
            .take()
            .ok_or_else(|| evidence(seal_height, "board lacks its Reflection schedule"))?;
        let sealed = board_record_digest_v1(&record)?;
        Ok(Self {
            sealed,
            reflection,
            opened,
            closed,
            opening_at_ms,
            reflected: false,
        })
    }

    // Return the publication that must immediately follow this receipt at its position.
    // Reflection changes the stored schedule without publishing a second row.
    fn receipt(
        &mut self,
        request: &FullVerificationRequestV1,
        seal: GovernanceAnchorV1,
        height: u64,
        time: u64,
        anchor: Anchor,
        event: &LifecycleAppliedV1,
    ) -> Result<Option<Publication>, FinalizedIntervalErrorV1> {
        let context = &request.context;
        let body_context = context.body_context();
        let body = body_context.body_role;
        let scope = *context.scope();
        let anchors = request.anchors;
        let mut pending = None;
        let same_attempt = event.governance_attempt_id == body_context.governance_attempt_id;
        let touches_scope = event.board.is_some_and(|board| board.scope == scope);
        if !same_attempt && !touches_scope {
            return Ok(None);
        }
        let Some(at) = anchor.pass_anchor() else {
            return Err(evidence(height, "unpositioned ballot receipt"));
        };
        let (expected, digest) = match event.item {
            Item::CloseInvitations {
                body: role,
                election,
            } if role == body && election == body_context.election_attempt_id => {
                pending = Some(Publication::Seal);
                (seal, self.sealed)
            }
            Item::AdvancePhase {
                body: role,
                phase: DeliberationPhaseV1::Deliberation,
            } if role == body => {
                let notice = seal
                    .timestamp_ms
                    .checked_add(context.policy().binding.vote_notice_ms);
                if self.reflected
                    || at.height <= seal.height
                    || (at.height, at.position)
                        >= (anchors.opening.height, anchors.opening.position)
                    || time < seal.timestamp_ms
                    || notice.map(|end| end.max(time)) != Some(self.opening_at_ms)
                {
                    return Err(evidence(height, "inconsistent ballot Reflection schedule"));
                }
                self.reflected = true;
                (*at, self.reflection)
            }
            Item::OpenBallot { body: role } if role == body => {
                pending = Some(Publication::Opening);
                (anchors.opening, self.opened)
            }
            Item::CloseBallot { body: role } if role == body => {
                pending = Some(Publication::Closure);
                (anchors.closure, self.closed)
            }
            _ if !touches_scope => return Ok(None),
            _ => return Err(evidence(height, "unexpected item changed the ballot board")),
        };
        if !same_attempt
            || *at != expected
            || at.height != height
            || at.timestamp_ms != time
            || event.board
                != Some(LifecycleBoardDigestV1 {
                    scope,
                    record_digest: digest,
                })
        {
            return Err(evidence(
                height,
                "ballot receipt disagrees with its board or anchor",
            ));
        }

        Ok(pending)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Publication {
    Seal,
    Opening,
    Clock,
    Closure,
}

fn governance(
    block: &VerifiedSumeragiBlock,
    request: &FullVerificationRequestV1,
    seal: GovernanceAnchorV1,
    trace: &mut BoardTrace,
) -> Result<(), FinalizedIntervalErrorV1> {
    let height = block.height();
    let time = u64::try_from(block.header().creation_time().as_millis())
        .map_err(|_| evidence(height, "block timestamp overflow"))?;
    let context = &request.context;
    let body_context = context.body_context();
    let scope = *context.scope();
    let anchors = request.anchors;
    let mut seen = [false; 4];
    let mut pending = None;
    for output in block.block().execution_outputs() {
        let ExecutionOutputV1::GovernanceBlockStart(row) = output else {
            break;
        };
        // A positioned output is the second row of the same item's receipt. A generic
        // ticket, a receipt from another attempt, or a receipt without its output fails.
        let receipt = pending.take();
        let (publication, same) = match &row.event {
            Event::LifecycleApplied(event) if receipt.is_none() => {
                pending = trace.receipt(request, seal, height, time, row.anchor, event)?;
                continue;
            }
            Event::SealedCredentialListPublished(event)
                if event.body_context == *body_context
                    || event.body_instance_id == *context.body_instance_id() =>
            {
                (
                    Publication::Seal,
                    event == &request.seal && row.anchor == Anchor::Pass(seal),
                )
            }
            Event::CastingOpened(event)
                if event.scope == scope
                    || event.body_context == *body_context
                    || event.body_instance_id == *context.body_instance_id() =>
            {
                (
                    Publication::Opening,
                    trace.reflected
                        && event.scope == scope
                        && event.body_context == *body_context
                        && event.body_instance_id == *context.body_instance_id()
                        && event.policy_hash == *context.policy_hash()
                        && event.opening_at_ms == trace.opening_at_ms
                        && event.opening_at_ms <= time
                        && row.anchor == Anchor::Pass(anchors.opening),
                )
            }
            Event::CastingClockEstablished(event) if event.scope == scope => (
                Publication::Clock,
                event.casting_window_ms == context.policy().binding.casting_window_ms
                    && closing_ms_v1(time, event.casting_window_ms) == Some(event.closing_ms)
                    && row.anchor
                        == Anchor::CastingClockPrelude {
                            height,
                            timestamp_ms: time,
                        }
                    && time == anchors.casting_clock_timestamp_ms,
            ),
            Event::BallotClosed(record)
                if record.scope == scope
                    || record.body_instance_id == *context.body_instance_id() =>
            {
                (
                    Publication::Closure,
                    record == &request.closure_record
                        && row.anchor == Anchor::Pass(anchors.closure),
                )
            }
            _ if receipt.is_some() => {
                return Err(evidence(height, "missing ballot receipt output"));
            }
            _ => continue,
        };
        let index = publication as usize;
        let expected_receipt = (publication != Publication::Clock).then_some(publication);
        if !same || seen[index] || receipt != expected_receipt {
            return Err(evidence(
                height,
                "inconsistent or repeated ballot governance event",
            ));
        }
        seen[index] = true;
    }
    let heights = [
        seal.height,
        anchors.opening.height,
        anchors.casting_clock_height,
        anchors.closure.height,
    ];
    if pending.is_some() || heights.map(|at| at == height) != seen {
        return Err(evidence(
            height,
            "certified governance events differ from the claimed anchors",
        ));
    }
    Ok(())
}

fn replay_block(block: &VerifiedSumeragiBlock) -> Result<ReplayBlockV1, FinalizedIntervalErrorV1> {
    // The finality verifier authenticates the full executed wire and independently checks
    // both counted Merkle commitments, including their complete input/output leaf lists.
    let height = block.height();
    let signed = block.block();
    let outputs = signed.execution_outputs();
    let network_start = governance_start_row_count_v1(outputs);
    let mut ballots = Vec::new();
    for (index, input) in signed.network_entrypoints().enumerate() {
        let TransactionEntrypoint::AnonymousBallot(carrier) = input else {
            continue;
        };
        let input_index =
            u32::try_from(index).map_err(|_| evidence(height, "ballot input index overflow"))?;
        let position = network_start
            .checked_add(index)
            .ok_or_else(|| evidence(height, "ballot output index overflow"))?;
        let row = match outputs.get(position) {
            Some(ExecutionOutputV1::Network(row)) => row,
            Some(ExecutionOutputV1::NetworkWithLifecycle(row))
                if row.trigger_lifecycle.effects().is_empty() =>
            {
                &row.execution
            }
            _ => return Err(evidence(height, "ballot has no ordinary Network output")),
        };
        if row.input_index != input_index || !row.completions.is_empty() {
            return Err(evidence(
                height,
                "ballot source index or trigger completions differ",
            ));
        }
        let (recorded, expected) = match TransactionResultRef::from(&row.result).as_ref() {
            Ok(_) => (RecordedBallotResultV1::Accepted, Ok(Vec::new())),
            Err(TransactionRejectionRef::Baseline(
                TransactionRejectionReason::AnonymousBallot(reason),
            )) => (
                RecordedBallotResultV1::Rejected(*reason),
                Err(TransactionRejectionReason::AnonymousBallot(*reason)),
            ),
            _ => return Err(evidence(height, "unexpected ballot rejection family")),
        };
        if row.result != TransactionResult::new(expected) {
            return Err(evidence(height, "ballot result carries unrelated effects"));
        }
        let mut envelope = Vec::new();
        envelope.try_reserve_exact(carrier.as_bytes().len())?;
        envelope.extend_from_slice(carrier.as_bytes());
        ballots.try_reserve(1)?;
        ballots.push(ReplayBallotV1 {
            input_index,
            envelope,
            recorded,
        });
    }
    Ok(ReplayBlockV1 {
        height,
        timestamp_ms: u64::try_from(block.header().creation_time().as_millis())
            .map_err(|_| evidence(height, "block timestamp overflow"))?,
        ballots,
    })
}

/// Read and verify the target seal, opening, casting clock, closure and every ballot in the interval.
///
/// Supply an original independently selected global genesis verifier, optionally already advanced
/// through a prefix ending before the seal. The reader requests every remaining height including
/// blocks without ballots and consumes the verifier. It retains the current block, the verifier's
/// three recent decisions and the ballot reducer's bounded corpus. The caller supplies independently
/// checked other-scope contexts and, when checking a certificate, its expected result root.
/// The claimed board is checked against each positioned receipt and every accepted ballot.
/// Registration eligibility and the assignment history require separate evidence.
///
/// # Errors
/// Preserves certificate/availability refusal and source failures, and reports a wrong root,
/// noncontiguous origin, missing anchor, substituted result or additional execution effects.
pub fn verify_finalized_ballot_interval_v1(
    mut verifier: SumeragiFinalityVerifier,
    board: &BallotBoardV1,
    seal: GovernanceAnchorV1,
    other_scopes: Vec<Arc<ScopedBallotContextV1>>,
    certified_result_root: Option<Digest512>,
    mut fetch: impl FnMut(u64) -> Result<SumeragiFinalityProof, ReplaySourceErrorV1>,
) -> Result<FullVerificationV1, FinalizedIntervalErrorV1> {
    let record = *board
        .closure()
        .ok_or_else(|| evidence(seal.height, "board has no closure record"))?;
    let opening = record.opening_anchor;
    let clock = record.casting_clock_height;
    let closure = record.closure_anchor;
    let context = board.context();
    let prefix = verifier.authenticated_height().unwrap_or(0);
    if verifier.root_scope() != SumeragiRootScope::Global
        || verifier.initial_epoch().network_id != *context.network_id()
        || seal.timestamp_ms != board.sealed_timestamp_ms()
        || prefix >= seal.height
        || seal.height < 2
        || seal.height >= opening.height
        || opening.height.checked_add(1) != Some(clock)
        || clock > closure.height
    {
        return Err(evidence(
            seal.height,
            "wrong selected root, prefix or interval anchors",
        ));
    }
    let instance = checked_anonymous_body_instance_id_v1(
        context.body_context().election_attempt_id,
        board.roster_root(),
    )
    .map_err(FinalityReadError::from)?;
    if instance != *context.body_instance_id() {
        return Err(evidence(
            seal.height,
            "body instance differs from the sealed roster root",
        ));
    }
    let mut trace = BoardTrace::from_board(board, seal.height)?;
    let request = FullVerificationRequestV1 {
        context: Arc::clone(context),
        seal: SealedCredentialListPublishedV1 {
            body_context: *context.body_context(),
            body_instance_id: instance,
            roster_root: *board.roster_root(),
            list_digest: *context.list_digest(),
            registration_mapping_digest: record.registration_mapping_digest,
            sealed_list_bytes: SealedCredentialListBytesV1::from_list(
                &context.context().sealed_list()?,
            )?,
        },
        other_scopes,
        proposal_content_id: board.proposal_content_id(),
        anchors: ClosureAnchorsV1 {
            opening,
            casting_clock_height: clock,
            casting_clock_timestamp_ms: record.casting_clock_timestamp_ms,
            closure,
        },
        closure_record: record,
        certified_result_root,
    };
    verifier.retain_recent_decisions(3);
    let mut next = |height| -> Result<VerifiedSumeragiBlock, FinalizedIntervalErrorV1> {
        let proof = fetch(height)?;
        let block = verifier.verify(&proof)?;
        verifier.retain_recent_decisions(3);
        governance(&block, &request, seal, &mut trace)?;
        Ok(block)
    };
    for height in prefix + 1..opening.height {
        next(height)?;
    }
    let mut read_error = None;
    let blocks = (opening.height..=closure.height).map_while(|height| {
        match next(height).and_then(|block| replay_block(&block)) {
            Ok(block) => Some(Ok(block)),
            Err(error) => {
                read_error = Some(error);
                None
            }
        }
    });
    let verdict = verify_board_interval(&request, blocks, Some(board.entries()));
    read_error.map_or(Ok(verdict), Err)
}

#[cfg(test)]
#[path = "finalized_interval_tests.rs"]
mod tests;
