//! Closed portable-parent to original native-successor join after checkpoint bootstrap.
//!
//! Omitted bodies never become `CommittedBlock` or `CheckedFrameProjection`. The sealed
//! portable parent lends only successor predicates. A genuine full H+1 frame then passes
//! the unchanged native frame, quorum, availability and schedule verifier before becoming
//! the ordinary cursor. Query cursors retain the parent scalars with no invented wire fence:
//! a proof-capturing cursor starts its local source fence from the sealed portable identity
//! ([`portable_proof_source`]), which the final source join rewalks from the durable proof.

use super::{
    sealed_parent::{AuthorityOwner, SealedParent},
    *,
};
use iroha_data_model::sumeragi_finality::VerifiedPortableCheckpointV1;

/// Reverify the installed portable cut against the same original State publication.
/// This lends certified metadata only; callers cannot obtain native body custody at H.
pub(crate) fn portable_checkpoint_for_state(
    state: &(impl StateReadOnly + ?Sized),
) -> Result<Option<VerifiedPortableCheckpointV1>, ExecutionAttemptError<ChainReadError>> {
    let Some(height) = state.kura().checkpoint_prefix_height() else {
        return Ok(None);
    };
    let malformed = |reason: &str| ChainReadError::Malformed {
        height,
        reason: reason.into(),
    };
    let tip = state.native_execution_tip().ok_or_else(|| {
        malformed("portable authority requires the original published native execution tip")
    })?;
    if tip.height() != state.height() as u64
        || Some(tip.iroha_hash()) != state.latest_block_hash()
        || tip.height() < height
    {
        return Err(malformed("portable authority differs from the captured State cut").into());
    }
    let next = height
        .checked_add(1)
        .ok_or_else(|| malformed("checkpoint height overflows"))?;
    let sealed = ChainSource::State(state)
        .portable_checkpoint(next)?
        .ok_or_else(|| malformed("installed portable checkpoint disappeared"))?;
    let parent = sealed.checkpoint();
    if tip.root_scope() != parent.root_scope()
        || (tip.height() == height
            && (tip.iroha_hash() != parent.header().hash()
                || tip.core_hash() != parent.core_hash()
                || tip.result() != parent.result()))
    {
        return Err(malformed("portable checkpoint differs from native execution identity").into());
    }
    Ok(Some(sealed))
}

/// Start of the local proof-source fence for a cursor bootstrapped from a sealed portable
/// checkpoint H instead of signed genesis.
///
/// It binds the exact sealed parent and successor identities the portable verifier
/// authenticated. Its zero length marks it as no wire frame: every appended native frame
/// has a nonzero length, so this start can never equal a fence over genesis-to-H bodies the
/// store omits. The final source join recomputes it by rewalking the durable portable proof.
pub(crate) fn portable_proof_source(sealed: &VerifiedPortableCheckpointV1) -> Hash {
    let checkpoint = sealed.checkpoint();
    let header: Hash = checkpoint.header().hash().into();
    let mut identity = [0_u8; 160];
    identity[..32].copy_from_slice(header.as_ref());
    identity[32..64].copy_from_slice(&checkpoint.core_hash().0);
    identity[64..96].copy_from_slice(&checkpoint.result().0);
    identity[96..128].copy_from_slice(&sealed.successor_core_hash().0);
    identity[128..].copy_from_slice(&sealed.successor_result_hash().0);
    proof_source_append(
        proof_source_start(),
        checkpoint.header().height().get(),
        0,
        Hash::new(identity),
    )
}

impl<V: StateReadOnly + ?Sized> ChainSource<'_, V> {
    pub(super) fn portable_checkpoint(
        &self,
        target: u64,
    ) -> Result<Option<VerifiedPortableCheckpointV1>, ExecutionAttemptError<ChainReadError>> {
        let budget = match self {
            Self::State(view) => view.execution_budget(),
            Self::Pinned { budget, .. } => budget.clone(),
            Self::Frames { .. } => return Ok(None),
        };
        budget.with_deferred_refund_notifications(|_| {
            let mut window = crate::kura::checkpoint_prefix::ProofWindow::new(&budget);
            self.portable_checkpoint_in(target, &mut window)
        })
    }

    // The AMX terminal reader retains the same funded window across refusals.
    pub(super) fn portable_checkpoint_in(
        &self,
        target: u64,
        window: &mut crate::kura::checkpoint_prefix::ProofWindow,
    ) -> Result<Option<VerifiedPortableCheckpointV1>, ExecutionAttemptError<ChainReadError>> {
        let (kura, count, budget) = match self {
            Self::State(view) => {
                let hashes = view.block_hashes();
                (view.kura(), hashes.len(), view.execution_budget())
            }
            Self::Pinned {
                kura,
                hashes,
                budget,
                ..
            } => {
                let count = match hashes {
                    PinnedHashes::Slice(values) => values.len(),
                    PinnedHashes::Captured(values) => values.len(),
                    PinnedHashes::Snapshot { prefix, .. } => prefix.len() + 1,
                };
                (*kura, count, budget.clone())
            }
            Self::Frames { .. } => return Ok(None),
        };
        let hash_at = |index| match self {
            Self::State(view) => view.block_hashes().get(index).copied(),
            Self::Pinned { hashes, .. } => hashes.get(index).copied(),
            Self::Frames { .. } => None,
        };
        let Some(height) = kura.checkpoint_prefix_height() else {
            return Ok(None);
        };
        if target == GENESIS_HEIGHT {
            return Ok(None);
        }
        if target <= height {
            return Err(ChainReadError::NotInView { height: target }.into());
        }
        if !window.belongs_to(&budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        window
            .recheck(kura, self.chain_id(), *self.network_id(), count, &hash_at)
            .map(Some)
            .map_err(|error| {
                error.map_rejection(|error| ChainReadError::Malformed {
                    height,
                    reason: error.to_string(),
                })
            })
    }
}

/// Only a verified transferred parent can lend this transient predecessor.
pub(super) fn portable_parent(
    sealed: &VerifiedPortableCheckpointV1,
    instance: Hash32,
    scope: SumeragiRootScope,
    owner: AuthorityOwner<'_>,
) -> Result<SealedParent, ExecutionAttemptError<ChainReadError>> {
    let parent = sealed.checkpoint();
    let height = parent.header().height().get();
    let outcome = &parent.certified_result().commitment().schedule;
    if parent.root_scope() != scope || sealed.successor_header().instance != instance {
        return Err(ChainReadError::WrongInstance { height }.into());
    }
    let params = sealed.predecessor().map_or_else(
        || *outcome.next.params(),
        |previous| {
            *previous
                .certified_result()
                .commitment()
                .schedule
                .next
                .params()
        },
    );
    // The portable cursor authenticated these exact three slots.
    SealedParent::new(
        ParentProjection {
            height,
            iroha_hash: parent.header().hash(),
            core_hash: parent.core_hash(),
            result: parent.result(),
            root_scope: scope,
            beacon: ParentBeacon::from_checked(
                parent.certified_result().commitment(),
                parent.core_header(),
            ),
        },
        outcome,
        params,
        owner,
    )
}

impl<V: StateReadOnly + ?Sized> CertifiedChain<'_, V> {
    /// Rewalk the sealed prefix from the attestation's exact genesis decision, then
    /// authenticate the original full successor and every native frame up to the target.
    /// Neither a prior genesis-only read nor a shared prefix may skip this source check.
    #[inline(never)]
    pub(in crate::sumeragi) fn certified_portable_attestation(
        &self,
        height: u64,
        genesis: (HashOf<IrohaHeader>, Hash32, Hash32),
    ) -> Result<CertifiedBlock, ExecutionAttemptError<ChainReadError>> {
        let view = match &self.source {
            ChainSource::State(view) if self.terminal.is_none() => *view,
            _ => return Err(ChainReadError::NotInView { height }.into()),
        };
        self.root.require_current(height)?;
        let kura = view.kura();
        let cut = kura
            .checkpoint_prefix_height()
            .filter(|cut| height > *cut)
            .ok_or(ChainReadError::NotInView { height })?;
        // A funded proof-window recheck only lends the cut. Attestation also
        // needs the original genesis decision from the interior of the prefix.
        let hashes = view.block_hashes();
        let mut first = None;
        let sealed = kura
            .walk_checkpoint_prefix_lookup(
                view.chain_id(),
                *view.network_id(),
                hashes.len(),
                &|index| hashes.get(index).copied(),
                &mut |parent| {
                    if parent.header().height().get() == GENESIS_HEIGHT {
                        first = Some((parent.header().hash(), parent.core_hash(), parent.result()));
                    }
                    Ok(())
                },
            )
            .map_err(|error| {
                error.map_rejection(|error| ChainReadError::Malformed {
                    height: cut,
                    reason: error.to_string(),
                })
            })?
            .ok_or(ChainReadError::NotInView { height })?;
        if first != Some(genesis) {
            return Err(ChainReadError::ForeignGenesis.into());
        }
        let mut prefix = self.join_portable_successor(&sealed)?;
        self.check_certificate_at_prefix(&mut prefix, self.source.block(height)?, height)
    }

    pub(super) fn portable_native_prefix(
        &self,
        target: u64,
    ) -> Result<Option<VerifiedPrefix>, ExecutionAttemptError<ChainReadError>> {
        let Some(sealed) = self.source.portable_checkpoint(target)? else {
            return Ok(None);
        };
        self.join_portable_successor(&sealed).map(Some)
    }

    fn join_portable_successor(
        &self,
        sealed: &VerifiedPortableCheckpointV1,
    ) -> Result<VerifiedPrefix, ExecutionAttemptError<ChainReadError>> {
        let mut parent = portable_parent(
            sealed,
            self.instance,
            self.root_scope,
            AuthorityOwner::Transient,
        )?;
        let height = sealed.successor_header().height;
        let original = read_frame_with_validation(
            self.source.block(height)?,
            height,
            self.root_scope,
            &mut parent.validation,
        )?;
        if original.header() != Some(sealed.successor_header())
            || original.certified_result() != sealed.successor_result()
        {
            return Err(ChainReadError::HeaderMismatch { height }.into());
        }
        let prepared = self.verification_context().prepare_advance_source(
            &mut parent.borrowed(),
            CertificateSource::Original(&original),
            None,
            (false, None),
            None,
            None,
        )?;
        Ok(VerifiedPrefix {
            tip: original,
            schedule: prepared.schedule,
            authority: prepared.authority,
            validation: parent.validation,
            proof_source: None,
        })
    }
}

impl QueryCertifiedChain<'_> {
    pub(super) fn portable_query_prefix(
        &self,
        target: u64,
    ) -> Result<Option<query_reader::QueryPrefix>, ExecutionAttemptError<ChainReadError>> {
        let Some(sealed) = self.source.portable_checkpoint(target)? else {
            return Ok(None);
        };
        let parent = portable_parent(
            &sealed,
            self.instance,
            self.root_scope,
            AuthorityOwner::Query,
        )?;
        // Only a proof-capturing cursor carries a source fence, as from signed genesis.
        let proof_source = self
            .proof_source_genesis
            .map(|_| portable_proof_source(&sealed));
        schedule_custody::check_prefix(&parent.schedule)?;
        Ok(Some(query_reader::QueryPrefix {
            tip: parent.tip,
            wire: None,
            schedule: parent.schedule,
            authority: parent.authority,
            validation: parent.validation,
            proof_source,
            portable_successor: Some((
                sealed.successor_header().height,
                sealed.successor_core_hash(),
                sealed.successor_result_hash(),
            )),
            taira_successor: None,
        }))
    }
}

impl PrefixVerifierContext {
    /// Re-verify an actual frame for the same fully checked native decision after a resume join.
    pub(super) fn prepare_retained_native_certificate(
        &self,
        prefix: &mut VerifiedPrefix,
        offered: &CommittedBlock,
        funded: Option<(PrefixArtifacts, &iroha_allocation::AllocationBudget)>,
    ) -> Result<CertificateVerdict, ExecutionAttemptError<ChainReadError>> {
        let height = offered.height();
        if height != prefix.tip.height()
            || offered.block_hash() != prefix.tip.block_hash()
            || offered.core_hash != prefix.tip.core_hash
            || offered.result != prefix.tip.result
        {
            return Err(ChainReadError::NotInView { height }.into());
        }
        let config = prefix
            .schedule
            .ready(height)
            .and_then(|scheduled| scheduled.height_config_with_validation(&mut prefix.validation))
            .map_err(|error| ChainReadError::Committee {
                height,
                reason: error.to_string(),
            })?;
        let (artifacts, budget) = funded.unzip();
        self.prepare_certificate(offered, &prefix.authority, Some(&config), artifacts, budget)
    }
}

#[cfg(test)]
mod tests;
