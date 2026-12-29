//! One-time root at A, the last archived block of the original Taira network.
//!
//! Compiled only with the feature `taira-cut`, which no node package enables. A separate program
//! (working choice 17) makes A+1 and A+2 with it, on private copies that end at A. A node start
//! needs a commissioned boundary, whose first current block is A+1. That block does not exist
//! here, so every node start keeps refusing these stores.
//!
//! The root comes only from [`Kura::taira_cut_decisions`]: the two last decisions of the archive
//! walk that opened this private copy with pins for F and A. The State only has to agree with it.
//! No vote rule, quorum or certificate check changes. A+1 is verified under the schedule that A
//! certified, exactly as after the adoption. Only the commissioned pin of A+1 is absent.
//!
//! TODO: delete this module with the feature after the adoption.

use super::{taira_prefix::TairaRoot, *};
use iroha_data_model::sumeragi_finality::{
    pq::TAIRA_CHAIN_ID_V1, taira_history::TairaSourceAnchorV1,
};

#[cfg(test)]
mod tests;

/// The audited decision of A while it is the published tip of `view`.
///
/// `None` on every store that was not opened at the cut, and after A+1 is applied. The native
/// execution tip never supplies a value here: it must equal the audited decision.
///
/// # Errors
/// The published tip at A is not the audited decision.
pub(crate) fn archived_tip<'v>(
    view: &'v (impl StateReadOnly + ?Sized),
) -> Result<Option<&'v TairaSourceAnchorV1>, ChainReadError> {
    let Some([_, archived]) = view.kura().taira_cut_decisions() else {
        return Ok(None);
    };
    let archived = archived.as_ref();
    let height = archived.height();
    if u64::try_from(view.height()).ok() != Some(height) {
        return Ok(None);
    }
    if view.latest_block_hash() != Some(archived.block_hash())
        || view.native_execution_tip().is_none_or(|tip| {
            tip.height() != height
                || tip.root_scope() != SumeragiRootScope::Global
                || tip.iroha_hash() != archived.block_hash()
                || tip.core_hash().0 != archived.core_hash()
                || tip.result().0 != archived.result()
                || u128::from(tip.creation_time_ms())
                    != archived.header().creation_time().as_millis()
        })
    {
        return Err(ChainReadError::Discontinuous { height });
    }
    Ok(Some(archived))
}

/// The authenticated root of a private copy at A, A+1 or A+2.
///
/// It makes every check of [`super::taira_prefix::checked_root`] except the pin of A+1, and it
/// refuses a State above A+2. No signed boundary names A+1 yet, so this root takes A+1 from the
/// State itself. The proof of A+1 is its certificate, which the reader of the chain verifies.
///
/// # Errors
/// A store that was not opened at the cut, another chain, network or foundation, a State that
/// differs from the audited decision or ends outside A to A+2, or a changed physical frame.
pub(super) fn cut_root(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<TairaRoot, ExecutionAttemptError<ChainReadError>> {
    let kura = view.kura();
    let foreign = || ChainReadError::ForeignGenesis;
    let [_, archived] = kura.taira_cut_decisions().ok_or_else(foreign)?;
    let origin = kura.taira_origin().ok_or_else(foreign)?;
    let foundation = kura.upgrade_checkpoint().ok_or_else(foreign)?;
    let [genesis_wire, archived_wire] = kura.taira_archived_wire_hashes().ok_or_else(foreign)?;
    let tip = view.native_execution_tip().ok_or_else(foreign)?;
    if kura.checkpoint_prefix_height().is_some()
        || view.chain_id().as_ref() != TAIRA_CHAIN_ID_V1
        || view.network_id() != &archived.network_id()
        || crate::runtime::checkpoint::committed_anchor(view.world()).is_none_or(|anchor| {
            anchor.record.height != foundation.height
                || &anchor.record.block_hash != foundation.block_hash.as_ref()
        })
        || tip.root_scope() != SumeragiRootScope::Global
        || u64::try_from(view.height()).ok() != Some(tip.height())
        || view.latest_block_hash() != Some(tip.iroha_hash())
    {
        return Err(foreign().into());
    }
    let first = first_current(view, archived)?;
    let root = TairaRoot::at_cut(origin, Arc::clone(archived), first)?;
    let budget = view.execution_budget();
    for (height, hash, wire) in [
        (GENESIS_HEIGHT, origin.header().hash(), Some(genesis_wire)),
        (foundation.height, foundation.block_hash, None),
        (
            archived.height(),
            archived.block_hash(),
            Some(archived_wire),
        ),
    ] {
        let index = require_slot(view, height, hash)?;
        if let Some(audited) = wire {
            taira_resume::check_audited_frame(kura, &budget, index, hash, audited)?;
        }
    }
    if tip.height() > archived.height() {
        require_slot(view, root.first_current(), first.0)?;
    }
    Ok(root)
}

/// The verifier identity of the root at the cut. Every other store takes the ordinary path.
///
/// [`taira_resume::taira_context`] and the two functions behind [`authenticated_root`] are pinned
/// by the reviewed driver model, and they refuse a State without a commissioned boundary. So the
/// one-time source is chosen here, before them, and they stay as they are.
///
/// # Errors
/// Every refusal of [`cut_root`] on a store at the cut, and of the ordinary path elsewhere.
pub(super) fn taira_context(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<Option<PrefixVerifierContext>, ExecutionAttemptError<ChainReadError>> {
    if view.kura().taira_cut_decisions().is_none() {
        return taira_resume::taira_context(view);
    }
    cut_root(view).map(|root| Some(root.context()))
}

/// The authenticated instance and root scope, chosen as in [`taira_context`].
///
/// # Errors
/// As [`taira_context`], and every refusal of the reader of an ordinary genesis.
pub(crate) fn authenticated_root(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<(Hash32, SumeragiRootScope), ExecutionAttemptError<ChainReadError>> {
    if view.kura().taira_cut_decisions().is_none() {
        return taira_resume::authenticated_root(view);
    }
    let context = cut_root(view)?.context();
    Ok((context.instance, context.root_scope))
}

/// The instance of [`authenticated_root`].
///
/// # Errors
/// As [`authenticated_root`].
pub(crate) fn authenticated_instance(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<Hash32, ExecutionAttemptError<ChainReadError>> {
    if view.kura().taira_cut_decisions().is_none() {
        return taira_resume::authenticated_instance(view);
    }
    cut_root(view).map(|root| root.context().instance)
}

// Hash and result of the first current decision, as this State already executed and published it.
// At A no such block exists. A itself stands there: no A+1 can have the hash of A, so a reader
// that asks for the first current decision refuses.
fn first_current(
    view: &(impl StateReadOnly + ?Sized),
    archived: &TairaSourceAnchorV1,
) -> Result<(HashOf<IrohaHeader>, Hash32), ExecutionAttemptError<ChainReadError>> {
    if archived_tip(view)?.is_some() {
        return Ok((archived.block_hash(), Hash32(archived.result())));
    }
    let tip = view
        .native_execution_tip()
        .ok_or(ChainReadError::ForeignGenesis)?;
    match tip.height().checked_sub(archived.height()) {
        Some(1) => Ok((tip.iroha_hash(), tip.result())),
        Some(2) => {
            // The receipt of A+2 is bound to the native tip and names its parent and result.
            let height = tip.height();
            let receipt = committed_block(view, height)?;
            let parent = receipt
                .block()
                .header()
                .prev_block_hash()
                .ok_or(ChainReadError::Discontinuous { height })?;
            let header = receipt
                .header()
                .ok_or(ChainReadError::HeaderMismatch { height })?;
            Ok((parent, header.parent_result))
        }
        // Before A, and above the two blocks that the run may make.
        _ => Err(ChainReadError::ForeignGenesis.into()),
    }
}

// The published journal and the durable journal hold `hash` at `height`.
fn require_slot(
    view: &(impl StateReadOnly + ?Sized),
    height: u64,
    hash: HashOf<IrohaHeader>,
) -> Result<NonZeroUsize, ChainReadError> {
    let index = usize::try_from(height)
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or(ChainReadError::NotCommitted { height })?;
    if view.block_hashes().get(index.get() - 1) != Some(&hash)
        || view.kura().get_durable_block_hash(index) != Some(hash)
    {
        return Err(ChainReadError::NotInView { height });
    }
    Ok(index)
}
