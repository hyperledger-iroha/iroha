//! Authority for executing a current Taira suffix over a strictly audited archive.
//! An archive supplies the signed instance and a sealed predecessor, never a
//! current body, an execution receipt for genesis or a reusable certificate verdict.

use super::{
    taira_prefix::{TairaRoot, checked_root},
    *,
};
use iroha_data_model::sumeragi_finality::pq::TAIRA_CHAIN_ID_V1;

/// Select the authenticated instance without constructing a current genesis
/// reader on an adopted journal. No decoding error can select the other path.
pub(crate) fn authenticated_instance(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<Hash32, ExecutionAttemptError<ChainReadError>> {
    authenticated_root(view).map(|(instance, _)| instance)
}

/// Read only the independently authenticated identity needed to check
/// persisted root records. No receipt, voter set or execution is inferred.
pub(crate) fn authenticated_root(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<(Hash32, SumeragiRootScope), ExecutionAttemptError<ChainReadError>> {
    match taira_context(view)? {
        Some(context) => Ok((context.instance, context.root_scope)),
        None => {
            let chain = CertifiedChain::new(view)?;
            Ok((chain.instance(), chain.root_scope()))
        }
    }
}

// A local commit witness may differ across replicas. Compare only to this
// Kura owner's own physical bytes from the strict audit. Never decode these
// frames as current SignedBlocks or reacquire authority from a sidecar.
fn check_archived_wire(
    kura: &Kura,
    budget: &iroha_allocation::AllocationBudget,
    index: NonZeroUsize,
    hash: HashOf<IrohaHeader>,
    audited: Hash,
) -> Result<(), ExecutionAttemptError<ChainReadError>> {
    let mut frame = NativeCarrierAcquisition::new(kura, index, hash, budget.clone(), usize::MAX);
    budget.with_deferred_refund_notifications(|_| {
        frame.read_original()?;
        if frame
            .original_bytes()
            .is_none_or(|bytes| Hash::new(bytes.as_slice()) != audited)
        {
            return Err(ChainReadError::NotInView {
                height: index.get() as u64,
            }
            .into());
        }
        Ok(())
    })
}

/// Bind the original signed Taira origin, ratified foundation and encoding
/// boundary to this same published native State. Only ordinary stores return
/// None. The original snapshot walk authenticated the entire suffix and the
/// certified successor before publishing its native tip.
pub(super) fn taira_context(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<Option<PrefixVerifierContext>, ExecutionAttemptError<ChainReadError>> {
    let kura = view.kura();
    if kura.verified_adoption().is_some() {
        return taira_root(view).map(|root| root.map(|r| r.context()));
    }
    if !kura.has_taira_archive() {
        return Ok(None);
    }
    let foreign = || ChainReadError::ForeignGenesis;
    let origin = kura.taira_origin().ok_or_else(foreign)?;
    let pins = kura.taira_encoding_boundary().ok_or_else(foreign)?;
    let parent = kura.taira_archived_parent().ok_or_else(foreign)?;
    let [genesis_wire, archived_wire] = kura.taira_archived_wire_hashes().ok_or_else(foreign)?;
    let cut = kura.upgrade_checkpoint().ok_or_else(foreign)?;
    let tip = view.native_execution_tip().ok_or_else(foreign)?;
    if view.chain_id().as_ref() != TAIRA_CHAIN_ID_V1
        || view.network_id() != &origin.initial_epoch().network_id
        || pins
            .validate(*view.network_id(), cut.height, cut.block_hash)
            .is_err()
        || kura.checkpoint_prefix_height().is_some()
        || crate::runtime::checkpoint::committed_anchor(view.world()).is_none_or(|anchor| {
            anchor.record.height != cut.height
                || &anchor.record.block_hash != cut.block_hash.as_ref()
        })
        || tip.root_scope() != SumeragiRootScope::Global
        || usize::try_from(tip.height()).ok() != Some(view.height())
        || view.latest_block_hash() != Some(tip.iroha_hash())
        || tip.height() <= pins.last_archived
        || parent.genesis_hash() != origin.header().hash()
        || parent.network_id() != *view.network_id()
        || parent.height() != pins.last_archived
        || parent.block_hash() != pins.archived_block
        || parent.result() != pins.archived_result
    {
        return Err(foreign().into());
    }
    // Boundary validation above guarantees that A + 2 is representable.
    let first = pins.last_archived + 1;
    if tip.height() == first && tip.result().0 != pins.current_result {
        return Err(ChainReadError::Discontinuous { height: first }.into());
    }
    let budget = view.execution_budget();
    for (height, hash, wire) in [
        (GENESIS_HEIGHT, origin.header().hash(), Some(genesis_wire)),
        (cut.height, cut.block_hash, None),
        (pins.last_archived, pins.archived_block, Some(archived_wire)),
        (first, pins.current_block, None),
    ] {
        let index = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(ChainReadError::NotCommitted { height })?;
        if view.block_hashes().get(index.get() - 1) != Some(&hash)
            || kura.get_durable_block_hash(index) != Some(hash)
        {
            return Err(ChainReadError::NotInView { height }.into());
        }
        if let Some(audited) = wire {
            check_archived_wire(kura, &budget, index, hash, audited)?;
        }
    }
    Ok(Some(PrefixVerifierContext {
        instance: origin.instance(),
        root_scope: SumeragiRootScope::Global,
    }))
}

/// [`check_archived_wire`] for the reader root in [`super::taira_prefix::checked_root`].
pub(super) fn check_audited_frame(
    kura: &Kura,
    budget: &iroha_allocation::AllocationBudget,
    index: NonZeroUsize,
    hash: HashOf<IrohaHeader>,
    audited: Hash,
) -> Result<(), ExecutionAttemptError<ChainReadError>> {
    check_archived_wire(kura, budget, index, hash, audited)
}

/// The archived root for chain readers, bound to the same published native State as
/// [`taira_context`]. It carries the sealed decision at A, which the identity does not need.
///
/// It makes every check of [`taira_context`] itself and never takes an identity from it. That
/// function stays apart, because the reviewed `Sumeragi.DriverPipeline` model pins its text. No
/// proof covers this function: a change here must be compared with [`taira_context`] by hand.
pub(super) fn taira_root(
    view: &(impl StateReadOnly + ?Sized),
) -> Result<Option<TairaRoot>, ExecutionAttemptError<ChainReadError>> {
    let kura = view.kura();
    #[cfg(feature = "taira-cut")]
    if kura.taira_cut_decisions().is_some() {
        return super::taira_cut::cut_root(view).map(Some);
    }
    let Some(root) = TairaRoot::from_kura(kura)? else {
        return Ok(None);
    };
    let foreign = || ChainReadError::ForeignGenesis;
    let cut = kura.upgrade_checkpoint().ok_or_else(foreign)?;
    let tip = view.native_execution_tip().ok_or_else(foreign)?;
    if let Some(approval) = root.approved() {
        if tip.height() < cut.height
            || usize::try_from(tip.height()).ok() != Some(view.height())
            || tip.root_scope() != approval.facts().root_scope
            || view.latest_block_hash() != Some(tip.iroha_hash())
            || (tip.height() == cut.height
                && (tip.iroha_hash(), tip.core_hash(), tip.result()) != root.decision())
            || crate::runtime::checkpoint::committed_anchor(view.world())
                .is_some_and(|anchor| &anchor.record != approval.record())
        {
            return Err(foreign().into());
        }
        return checked_root(
            kura,
            view.chain_id(),
            view.network_id(),
            &|i| view.block_hashes().get(i),
            &view.execution_budget(),
        );
    }
    if crate::runtime::checkpoint::committed_anchor(view.world()).is_none_or(|anchor| {
        anchor.record.height != cut.height || &anchor.record.block_hash != cut.block_hash.as_ref()
    }) || tip.root_scope() != SumeragiRootScope::Global
        || usize::try_from(tip.height()).ok() != Some(view.height())
        || view.latest_block_hash() != Some(tip.iroha_hash())
        || tip.height() <= root.last_archived()
    {
        return Err(foreign().into());
    }
    root.check_tip(tip.height(), tip.result())?;
    checked_root(
        kura,
        view.chain_id(),
        view.network_id(),
        &|index| view.block_hashes().get(index),
        &view.execution_budget(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_allocation::AllocationBudget;

    #[test]
    fn ordinary_genesis_keeps_its_native_reader_and_exact_wire_check() {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let view = chain.state().view();
        assert!(taira_context(&view).unwrap().is_none());
        assert_eq!(authenticated_instance(&view).unwrap(), chain.instance());
        assert_eq!(
            authenticated_root(&view).unwrap(),
            (chain.instance(), SumeragiRootScope::Global)
        );
        let hash = chain.genesis().hash();
        let index = NonZeroUsize::MIN;
        let source = view.kura().native_frame_read(1, hash).unwrap().unwrap();
        let budget = view.execution_budget();
        let len = source.wire_len();
        let wire = source.read(len, &budget).unwrap().unwrap();
        let digest = Hash::new(wire.as_slice());
        drop(wire);
        check_archived_wire(view.kura(), &budget, index, hash, digest).unwrap();
        assert!(matches!(
            check_archived_wire(view.kura(), &budget, index, hash, Hash::new(b"changed")),
            Err(ExecutionAttemptError::Rejected(ChainReadError::NotInView {
                height: 1
            }))
        ));
        assert!(matches!(
            check_archived_wire(view.kura(), &AllocationBudget::new(0), index, hash, digest),
            Err(ExecutionAttemptError::Deferred(_))
        ));
    }
}
