//! Native certificates anchored in the captured original execution tip.
//!
//! Native source and verifier refusals retain their original local owner through every
//! State-backed read. The walk's fixed coordinates retain the original view's allocation pool.
//! TODO: original source/decoder/cryptographic nested allocations still need complete funding;
//! one charged coordinate array does not account for that separate retained graph.

use super::*;
use iroha_data_model::query::error::QueryExecutionFail;

mod execution_walk;
pub(super) mod parent_service_attempt;
pub use parent_service_attempt::ParentServicePreparation;
mod parent_service_copy;
mod parent_service_qc;
#[cfg(test)]
pub use parent_service_copy::{
    ParentServiceCopyAdmissionProbe, observe_parent_service_copy_admission,
};
use parent_service_qc::ParentServiceQcPreparation;
mod parent_service_context;
mod parent_service_inputs;
mod parent_service_relation;
mod parent_service_signers;
use crate::block::ahead::EarlyEquations;
use parent_service_context::{
    ParentServiceBlock, parent_service_authority, verify_service_boundary,
};
#[cfg(any(test, feature = "iroha-core-tests", feature = "bench"))]
pub use parent_service_qc::admit_parent_service_fixture;
#[cfg(test)]
pub use parent_service_qc::{ParentServiceQcAdmissionProbe, observe_parent_service_qc_admission};
#[cfg(test)]
pub use parent_service_signers::{
    ParentServiceSignersAdmissionProbe, observe_parent_service_signers_admission,
};
use parent_service_signers::{ParentServiceSignersPreparation, RetainedSigners};

#[cfg(test)]
mod authority_regressions;
#[cfg(test)]
mod portable_parent_service_tests;

use super::funded_authority::FundedExecutionAuthority;

impl<'v, V: StateReadOnly + ?Sized> CertifiedChain<'v, V> {
    /// Read an ascending interval from this view's original execution authority.
    ///
    /// The starting parent is acquired once through the reverse native ancestry. Each
    /// following source frame is then read once and verified by the same native successor
    /// relation as [`Self::certified_from_execution`]. Only the parent and current receipt
    /// plus bounded fixed original coordinates are retained. Every yielded result matches
    /// its own original coordinate; genesis also waits for H2 to authenticate its result.
    /// The constructor and this entire lazy walk must share one source admission callback
    /// and one inherited allocation scope; returning this iterator does not retain a scope.
    ///
    /// # Errors
    /// Refuses non-State sources, reversed/out-of-view intervals, missing original execution
    /// authority, unavailable or changed ancestry, invalid certificates and resource refusal.
    /// The iterator stops after its first error and never emits a partially verified block.
    pub(crate) fn walk_from_execution<'r>(
        &'r self,
        from: NonZeroUsize,
        to: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>> + 'r,
    ) -> impl Iterator<Item = Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>>> + 'r
    {
        execution_walk::OriginalExecutionWalk::new(self, from, to, before_read)
    }

    /// Authenticate signed genesis after admitting its exact canonical source frame.
    ///
    /// Use the same admission callback and allocation scope for later certificate reads
    /// so genesis cannot escape the request's cumulative source allowance. This performs
    /// no execution authentication: native reads still require the original State tip.
    ///
    /// On a store adopted from the original Taira network this admits and rechecks the two
    /// archived frames that its root names, genesis and the last archived block, instead.
    ///
    /// # Errors
    /// Refuses missing or changed canonical genesis, source/decode resource exhaustion,
    /// and genesis that does not authenticate this State's network and chain instance.
    pub fn new_with_source_admission(
        view: &'v V,
        mut before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<Self, ExecutionAttemptError<QueryExecutionFail>> {
        if let Some(root) =
            TairaRoot::from_kura(view.kura()).map_err(|error| query_chain_failure(error.into()))?
        {
            for height in [GENESIS_HEIGHT, root.last_archived()] {
                let length = bounded_native_carrier_extent(view, height, usize::MAX)
                    .map_err(query_chain_failure)?;
                before_read(1, length as u64)?;
            }
            // The constructor binds the same root to this view and rereads both frames.
            return Self::new(view).map_err(query_chain_failure);
        }
        let genesis = view.canonical_history().block_with_admission(
            NonZeroUsize::new(usize::try_from(GENESIS_HEIGHT).expect("genesis height fits usize"))
                .expect("genesis height is nonzero"),
            before_read,
        )?;
        Self::from_genesis(ChainSource::State(view), genesis).map_err(query_chain_failure)
    }

    /// Authenticate a local certificate through this view's original execution tip.
    ///
    /// The exact parent and target are authenticated by the reverse native hash/result
    /// chain. The parent's executed schedule then supplies the target's authority and
    /// parameters. Exact BLS quorum and signed availability checks still run; the default
    /// verifier requires the exact native BLS quorum.
    /// A recent read therefore does not repeatedly decode every block since genesis.
    /// The caller admits each source frame before I/O and retains its allocation scope
    /// across the entire operation. No fresh per-frame decode budget is installed.
    ///
    /// # Errors
    /// Refuses genesis, non-State sources, missing original tip authority, exhausted
    /// source admission, changed execution ancestry or invalid native certificates.
    pub fn certified_from_execution(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        self.read_execution_pair::<false>(height, before_read)
    }

    /// Authenticate a recent local certificate through the tip that this State published it with.
    ///
    /// `published` was this State's own authenticated execution tip, so the read starts there and
    /// covers the target and its parent only, however many blocks followed. The present journal
    /// must still hold that block at that height. Every other check is the one of
    /// [`Self::certified_from_execution`]. What it reads depends on what this node retained, so
    /// never use it to determine on-chain costs.
    ///
    /// # Errors
    /// Refuses genesis, non-State sources, a tip that the present history does not contain,
    /// exhausted source admission, changed execution ancestry or invalid native certificates.
    pub fn certified_from_published_execution(
        &self,
        published: crate::state::NativeExecutionTip,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        let invalid = |message: &str| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(message.into()))
        };
        let ChainSource::State(view) = &self.source else {
            return Err(invalid(
                "certificate read requires original State authority",
            ));
        };
        let parent_height = published
            .height()
            .checked_sub(1)
            .and_then(|height| usize::try_from(height).ok())
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| invalid("genesis alone has no native CommitQC"))?;
        let mut parent = None;
        let mut current = None;
        view.canonical_history()
            .visit_executed_backwards_from_identity(
                crate::state::AuthenticatedExecutionIdentity::tip(published),
                parent_height,
                before_read,
                |receipt| {
                    if receipt.height() == published.height() {
                        current = Some(receipt);
                    } else {
                        parent = Some(receipt);
                    }
                    Ok(())
                },
            )?;
        let parent = parent.ok_or_else(|| invalid("authenticated parent is absent"))?;
        let current = current.ok_or_else(|| invalid("authenticated target is absent"))?;
        self.verify_executed_successor(&parent, current)
            .map_err(verification_attempt_failure)
    }

    /// Verify a submitted exact quorum and availability frame against the
    /// original execution and its parent's authorized schedule. Different
    /// exact quorums may certify the same result. Never compare the incoming
    /// voter set with one node's retained certificate, or return the latter
    /// as though it were the witness we checked.
    pub(crate) fn witnessed_execution(
        &self,
        height: NonZeroUsize,
        witness: &CommitCertificate,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<CommittedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        let ChainSource::State(view) = &self.source else {
            return Err(QueryExecutionFail::Conversion(
                "certificate witness requires original State authority".into(),
            )
            .into());
        };
        let context = self.verification_context();
        // The caller already matched a non-genesis height and header
        // against replicated State. Missing or damaged local history cannot
        // turn that claim into a permanent transaction failure.
        let unavailable = || {
            ExecutionAttemptError::<QueryExecutionFail>::Deferred(
                ivm::error::ExecutionDeferral::CanonicalHistoryUnavailable.into(),
            )
        };
        let (parent, current) =
            PrefixVerifierContext::execution_receipts::<false>(*view, height, before_read)
                .map_err(|error| match error {
                    ExecutionAttemptError::Deferred(original) => {
                        ExecutionAttemptError::Deferred(original)
                    }
                    ExecutionAttemptError::Rejected(_) => unavailable(),
                })?;
        let original = current
            .block()
            .commit_certificate()
            .ok_or_else(unavailable)?;
        if original.consensus_header() != witness.consensus_header()
            || original.result_preimage() != witness.result_preimage()
            || current.header().is_none()
        {
            return Err(QueryExecutionFail::Conversion(
                "certificate witness selects a different execution".into(),
            )
            .into());
        }
        let source = query_projection::WitnessCertificateSource {
            original: &current,
            certificate: witness,
        };
        context
            .prepare_successor_source(
                &parent,
                &current,
                &view.execution_budget(),
                None,
                CertificateSource::Witness(&source),
            )
            .map_err(verification_attempt_failure)?;
        Ok(current)
    }

    /// Off-chain publication may start at a previously authenticated execution
    /// checkpoint in this journal. Re-read both original receipts and verify the
    /// same native successor. Never use this path to determine on-chain costs.
    pub(in crate::sumeragi) fn certified_from_execution_checkpoints(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        self.read_execution_pair::<true>(height, before_read)
    }

    fn read_execution_pair<const USE_CHECKPOINTS: bool>(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        let ChainSource::State(view) = &self.source else {
            return Err(QueryExecutionFail::Conversion(
                "certificate read requires original State authority".into(),
            )
            .into());
        };
        if let Some(root) = self.taira_root() {
            let at = height.get() as u64;
            root.require_current(at)
                .map_err(|error| query_chain_failure(error.into()))?;
            if at == root.first_current() {
                return first_current_execution::<USE_CHECKPOINTS>(
                    root,
                    *view,
                    height,
                    before_read,
                );
            }
        }
        self.verification_context()
            .read_execution_pair::<USE_CHECKPOINTS>(*view, height, before_read)
    }

    fn taira_audit_context(
        view: &'v V,
    ) -> Result<PrefixVerifierContext, ExecutionAttemptError<QueryExecutionFail>> {
        super::taira_context(view)
            .map_err(query_chain_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Conversion("missing Taira replay authority".into()).into()
            })
    }

    /// Recheck the restored original tip and its durable certified successor
    /// before granting a Taira snapshot publication authority.
    ///
    /// # Errors
    /// Refuses missing archive authority, a changed source, invalid native
    /// succession or a local allocation or decoder refusal.
    pub(crate) fn certified_taira_snapshot_pair(
        view: &'v V,
        successor_hash: HashOf<IrohaHeader>,
    ) -> Result<(CommittedBlock, CertifiedBlock), ExecutionAttemptError<QueryExecutionFail>> {
        Self::taira_audit_context(view)?.certify_snapshot_pair(view, successor_hash)
    }

    /// Audit the native end of a replay over the authenticated Taira archive.
    /// The original archived genesis is never a current-format block source.
    ///
    /// # Errors
    /// Refuses an uncommissioned archive, a missing current pair, or a failed
    /// original-tip read or certificate verification. Local deferrals survive.
    pub(crate) fn certified_taira_replay_tip(
        view: &'v V,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        let context = Self::taira_audit_context(view)?;
        let boundary = view
            .kura()
            .taira_encoding_boundary()
            .ok_or_else(|| QueryExecutionFail::Conversion("missing Taira encoding pins".into()))?;
        context.certify_current_replay_pair(view, boundary.last_archived)
    }

    /// Verify one target and an optional older certificate in one original-tip walk.
    ///
    /// The selector runs only after the target's parent, exact quorum and signed
    /// availability are authenticated. It may select a strictly older non-genesis
    /// height. The same captured source, source-admission callback and allocation
    /// scope cover the whole walk; the ancestry walk never restarts. The constructor's
    /// signed-genesis read remains separately admitted.
    /// An immediately preceding selection reuses the original owned parent receipt.
    /// On a store adopted from the original Taira network the walk ends at the first current
    /// block, and a selection inside the archive is refused as soon as it is made.
    ///
    /// # Errors
    /// Rejects unavailable or changed ancestry, invalid certificates, exhausted
    /// source admission, genesis selections and selections at/above the target.
    pub fn certified_with_ancestor_from_execution(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        select: impl FnOnce(&CertifiedBlock) -> Result<Option<NonZeroUsize>, QueryExecutionFail>,
    ) -> Result<(CertifiedBlock, Option<CertifiedBlock>), ExecutionAttemptError<QueryExecutionFail>>
    {
        self.certified_with_ancestor_from_execution_into(
            height,
            before_read,
            select,
            |latest, ancestor| (latest, ancestor),
        )
    }

    /// Transfer the two completed certificates after the original ancestry walk retires.
    ///
    /// The same kernel backs the owned public reader. Its consuming destination runs only
    /// after every original source admission, selected certificate and presence check has
    /// succeeded; it introduces no graph clone, allocation, scope or authority verdict.
    ///
    /// The walk is its own phase and fills these two slots. Its receipts and working copies
    /// leave the stack before `finish` decodes the certificates again for a portable proof.
    #[inline(never)]
    pub(crate) fn certified_with_ancestor_from_execution_into<Output>(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        select: impl FnOnce(&CertifiedBlock) -> Result<Option<NonZeroUsize>, QueryExecutionFail>,
        finish: impl FnOnce(CertifiedBlock, Option<CertifiedBlock>) -> Output,
    ) -> Result<Output, ExecutionAttemptError<QueryExecutionFail>> {
        let mut latest = None;
        let mut ancestor = None;
        self.walk_certified_with_ancestor(height, before_read, select, &mut latest, &mut ancestor)?;
        match latest {
            Some(latest) => Ok(finish(latest, ancestor)),
            None => {
                Err(QueryExecutionFail::Conversion("authenticated target is absent".into()).into())
            }
        }
    }

    // Fills `ancestor` only after `latest`. An absent target is the caller's refusal.
    #[inline(never)]
    fn walk_certified_with_ancestor(
        &self,
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        select: impl FnOnce(&CertifiedBlock) -> Result<Option<NonZeroUsize>, QueryExecutionFail>,
        latest: &mut Option<CertifiedBlock>,
        ancestor: &mut Option<CertifiedBlock>,
    ) -> Result<(), ExecutionAttemptError<QueryExecutionFail>> {
        let invalid = |message: &str| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(message.into()))
        };
        if height.get() == 1 {
            return Err(invalid("genesis alone has no native CommitQC"));
        }
        let ChainSource::State(view) = &self.source else {
            return Err(invalid(
                "certificate read requires original State authority",
            ));
        };
        let root = self.taira_root();
        if let Some(root) = root {
            root.require_current(height.get() as u64)
                .map_err(|error| query_chain_failure(error.into()))?;
        }
        let floor = usize::try_from(self.first_current_height())
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| invalid("first current height exceeds this platform"))?;
        let mut select = Some(select);
        let mut target_height = height.get() as u64;
        let mut target = None;
        view.canonical_history().visit_executed_backwards_until(
            floor,
            height,
            before_read,
            |receipt| {
                if let Some(current) = target.take() {
                    let certified = self
                        .verify_executed_successor(&receipt, current)
                        .map_err(verification_attempt_failure)?;
                    if let Some(select) = select.take() {
                        let selected = select(&certified)?;
                        *latest = Some(certified);
                        let Some(selected) = selected else {
                            return Ok(core::ops::ControlFlow::Break(()));
                        };
                        if selected.get() <= 1 || selected >= height {
                            return Err(invalid(
                                "selected ancestor must precede the target and follow genesis",
                            ));
                        }
                        self.root
                            .require_current(selected.get() as u64)
                            .map_err(|error| query_chain_failure(error.into()))?;
                        target_height = selected.get() as u64;
                    } else {
                        *ancestor = Some(certified);
                        return Ok(core::ops::ControlFlow::Break(()));
                    }
                }
                if receipt.height() == target_height {
                    target = Some(receipt);
                }
                Ok(core::ops::ControlFlow::Continue(()))
            },
        )?;
        // The archive holds the parent of the first current block, so the walk above ended with
        // that receipt still waiting for its parent's authority.
        if let (Some(root), Some(current)) = (root, target.take()) {
            let certified = root
                .verify_first_execution(current, &view.execution_budget())
                .map_err(verification_attempt_failure)?;
            if let Some(select) = select.take() {
                if let Some(selected) = select(&certified)? {
                    return Err(query_chain_failure(
                        ChainReadError::Archived {
                            height: selected.get() as u64,
                        }
                        .into(),
                    ));
                }
                *latest = Some(certified);
            } else {
                *ancestor = Some(certified);
            }
        }
        if latest.is_some()
            && select.is_none()
            && target_height != height.get() as u64
            && ancestor.is_none()
        {
            return Err(invalid("authenticated selected ancestor is absent"));
        }
        Ok(())
    }

    // The State-only relation uses the source owner's existing physical pool.
    // This does not grant request funding: a request-native constructor must first
    // retain its own admitted source, rather than silently borrowing the node pool.
    fn original_execution_budget(
        &self,
    ) -> Result<iroha_allocation::AllocationBudget, VerificationReadError> {
        match &self.source {
            ChainSource::State(view) => Ok(view.execution_budget()),
            _ => Err(ChainReadError::Committee {
                height: 0,
                reason: "native execution authority requires its original State source pool".into(),
            }
            .into()),
        }
    }

    #[cfg(test)]
    fn executed_successor_authority<'a>(
        &self,
        parent: &'a CommittedBlock,
        current: &CommittedBlock,
    ) -> Result<FundedExecutionAuthority<'a>, VerificationReadError> {
        executed_successor_authority(parent, current, &self.original_execution_budget()?)
    }

    pub(super) fn verify_executed_successor(
        &self,
        parent: &CommittedBlock,
        current: CommittedBlock,
    ) -> Result<CertifiedBlock, VerificationReadError> {
        self.verification_context().verify_executed_successor(
            parent,
            current,
            &self.original_execution_budget()?,
        )
    }
}

// Authenticate the first current receipt through the State's native tip, then certify it
// against the sealed archived decision that owns its electorate.
fn first_current_execution<const USE_CHECKPOINTS: bool>(
    root: &TairaRoot,
    view: &(impl StateReadOnly + ?Sized),
    height: NonZeroUsize,
    before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
    let mut current = None;
    let history = view.canonical_history();
    let retain = |receipt: CommittedBlock| {
        current = Some(receipt);
        Ok(core::ops::ControlFlow::Continue(()))
    };
    if USE_CHECKPOINTS {
        history.visit_executed_backwards_from_checkpoints(height, height, before_read, retain)?;
    } else {
        history.visit_executed_backwards_until(height, height, before_read, retain)?;
    }
    let current = current.ok_or_else(|| {
        QueryExecutionFail::Conversion("authenticated first current block is absent".into())
    })?;
    root.verify_first_execution(current, &view.execution_budget())
        .map_err(verification_attempt_failure)
}

// Both State-view readers and the event-only source adapter use this same successor
// relation. The private context is derived from authenticated signed genesis,
// including the commissioned archive on Taira.
impl PrefixVerifierContext {
    // The certified successor lies outside the restored view's hash cut.
    // Read the parent's original receipt through the execution tip, then
    // reopen the pinned successor on that same Kura under the same pool.
    fn certify_snapshot_pair(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        successor_hash: HashOf<IrohaHeader>,
    ) -> Result<(CommittedBlock, CertifiedBlock), ExecutionAttemptError<QueryExecutionFail>> {
        let index = NonZeroUsize::new(view.height())
            .ok_or_else(|| QueryExecutionFail::Conversion("empty snapshot cut".into()))?;
        let successor = index.checked_add(1).ok_or_else(|| {
            QueryExecutionFail::Conversion("invalid snapshot successor height".into())
        })?;
        let mut parent = None;
        view.canonical_history().visit_executed_backwards_until(
            index,
            index,
            |_, _| Ok(()),
            |receipt| {
                parent = Some(receipt);
                Ok(core::ops::ControlFlow::Break(()))
            },
        )?;
        let parent = parent
            .ok_or_else(|| QueryExecutionFail::Conversion("missing snapshot tip receipt".into()))?;
        let budget = view.execution_budget();
        let current = read_durable_pinned_block(view.kura(), successor, successor_hash, &budget)
            .and_then(|block| read_frame(block, successor.get() as u64, self.root_scope))
            .map_err(query_chain_failure)?;
        let certified = self
            .verify_executed_successor(&parent, current, &budget)
            .map_err(verification_attempt_failure)?;
        Ok((parent, certified))
    }

    // Snapshot restore requires a current tip above A and replay executes its
    // successor. Neither member of this final pair may be an archived body.
    fn certify_current_replay_pair(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        last_archived: u64,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        let tip = view
            .native_execution_tip()
            .ok_or_else(|| QueryExecutionFail::Conversion("missing native replay tip".into()))?;
        if tip
            .height()
            .checked_sub(last_archived)
            .is_none_or(|count| count < 2)
        {
            return Err(ExecutionAttemptError::Rejected(
                QueryExecutionFail::Conversion(
                    "Taira replay requires a current parent and successor above the archive".into(),
                ),
            ));
        }
        let height = usize::try_from(tip.height())
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| QueryExecutionFail::Conversion("invalid native replay height".into()))?;
        self.read_execution_pair::<false>(view, height, |_, _| Ok(()))
    }

    fn read_execution_pair<const USE_CHECKPOINTS: bool>(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<CertifiedBlock, ExecutionAttemptError<QueryExecutionFail>> {
        let (parent, current) =
            Self::execution_receipts::<USE_CHECKPOINTS>(view, height, before_read)?;
        self.verify_executed_successor(&parent, current, &view.execution_budget())
            .map_err(verification_attempt_failure)
    }

    fn execution_receipts<const USE_CHECKPOINTS: bool>(
        view: &(impl StateReadOnly + ?Sized),
        height: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<(CommittedBlock, CommittedBlock), ExecutionAttemptError<QueryExecutionFail>> {
        let invalid = |message: String| {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(message))
        };
        let parent_height = height
            .get()
            .checked_sub(1)
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| invalid("genesis alone has no native CommitQC".into()))?;
        let mut parent = None;
        let mut current = None;
        let history = view.canonical_history();
        let retain = |receipt: CommittedBlock| {
            if receipt.height() == height.get() as u64 {
                current = Some(receipt);
            } else {
                parent = Some(receipt);
            }
            Ok(core::ops::ControlFlow::Continue(()))
        };
        if USE_CHECKPOINTS {
            history.visit_executed_backwards_from_checkpoints(
                parent_height,
                height,
                before_read,
                retain,
            )?;
        } else {
            history.visit_executed_backwards_until(parent_height, height, before_read, retain)?;
        }
        let parent = parent.ok_or_else(|| invalid("authenticated parent is absent".into()))?;
        let current = current.ok_or_else(|| invalid("authenticated target is absent".into()))?;
        Ok((parent, current))
    }

    pub(super) fn verify_executed_successor(
        &self,
        parent: &CommittedBlock,
        current: CommittedBlock,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<CertifiedBlock, VerificationReadError> {
        let certificate = self.prepare_executed_successor(parent, &current, budget, None, None)?;
        Ok(certificate.into_certified(current))
    }

    // The same complete certificate, availability and boundary relation can borrow
    // original admitted receipts when its consumer only needs their original QC bytes.
    fn prepare_executed_successor(
        &self,
        parent: &CommittedBlock,
        current: &CommittedBlock,
        budget: &iroha_allocation::AllocationBudget,
        workers: Option<std::sync::Arc<rayon::ThreadPool>>,
        measured: Option<&MeasuredBlockWire>,
    ) -> Result<CertificateVerdict, VerificationReadError> {
        let descriptor = measured.map(|measured| ParentCertificateSource {
            original: current,
            measured,
        });
        self.prepare_successor_source(
            parent,
            current,
            budget,
            workers,
            descriptor.as_ref().map_or(
                CertificateSource::Original(current),
                CertificateSource::Parent,
            ),
        )
    }

    fn prepare_successor_source(
        &self,
        parent: &CommittedBlock,
        current: &CommittedBlock,
        budget: &iroha_allocation::AllocationBudget,
        workers: Option<std::sync::Arc<rayon::ThreadPool>>,
        source: CertificateSource<'_>,
    ) -> Result<CertificateVerdict, VerificationReadError> {
        check_result_scope(parent, self.root_scope)?;
        check_result_scope(current, self.root_scope)?;
        let authority = executed_successor_authority(parent, current, budget)?;
        self.prepare_authorized_successor(
            &ParentProjection::from_original(parent),
            current,
            authority,
            workers,
            source,
        )
    }

    /// Verify the first successor of the original Taira archive with its projected
    /// parent, using the same certificate and boundary checks as ordinary blocks.
    pub(super) fn prepare_projected_successor(
        &self,
        parent: CheckedFrameRef<'_>,
        current: &CommittedBlock,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<CertificateVerdict, VerificationReadError> {
        check_projected_result_scope(&parent, self.root_scope)?;
        check_result_scope(current, self.root_scope)?;
        let authority = executed_projected_successor_authority(
            parent,
            CheckedFrameRef::from_original(current),
            budget,
        )?;
        self.prepare_authorized_successor(
            &parent.parent,
            current,
            authority,
            None,
            CertificateSource::Original(current),
        )
    }

    fn prepare_authorized_successor(
        &self,
        parent: &ParentProjection,
        current: &CommittedBlock,
        mut authority: FundedExecutionAuthority<'_>,
        workers: Option<std::sync::Arc<rayon::ThreadPool>>,
        source: CertificateSource<'_>,
    ) -> Result<CertificateVerdict, VerificationReadError> {
        authority.set_availability_pool(workers);
        let certificate = self.prepare_certificate_source_with_admission(
            source,
            authority.projection(),
            Some(authority.config()),
            None,
            &mut query_scratch_admission,
            None,
        )?;
        verify_projected_boundary_source(
            &CheckedFrameRef::from_original(current),
            parent,
            authority.projection(),
        )?;
        Ok(certificate)
    }
}

pub(super) fn executed_successor_authority<'a>(
    parent: &'a CommittedBlock,
    current: &CommittedBlock,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<FundedExecutionAuthority<'a>, VerificationReadError> {
    executed_projected_successor_authority_with_probe(
        CheckedFrameRef::from_original(parent),
        CheckedFrameRef::from_original(current),
        budget,
        || {
            #[cfg(test)]
            parent_service_admission_probe(parent, current);
        },
    )
}

pub(super) fn executed_projected_successor_authority<'a>(
    parent: CheckedFrameRef<'a>,
    current: CheckedFrameRef<'_>,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<FundedExecutionAuthority<'a>, VerificationReadError> {
    executed_projected_successor_authority_with_probe(parent, current, budget, || {})
}

fn executed_projected_successor_authority_with_probe<'a>(
    parent: CheckedFrameRef<'a>,
    current: CheckedFrameRef<'_>,
    budget: &iroha_allocation::AllocationBudget,
    before_admission: impl FnOnce(),
) -> Result<FundedExecutionAuthority<'a>, VerificationReadError> {
    let height = current.parent.height;
    let malformed = |reason: String| ChainReadError::Committee { height, reason };
    if !current.extends(&parent.parent) {
        return Err(ChainReadError::Discontinuous { height }.into());
    }
    parent
        .schedule
        .validate_successor(current.schedule)
        .map_err(|error| malformed(error.to_string()))?;
    let schedule::ScheduledSlot::Ready(scheduled) = &parent.schedule.next else {
        return Err(malformed("parent has no authorized successor".into()).into());
    };
    before_admission();
    FundedExecutionAuthority::admit(scheduled, height, budget)
}

/// Charge the inherited request allowance before allocating verification scratch.
pub(super) fn query_scratch_admission(bytes: usize) -> Result<(), ExecutionDeferred> {
    #[cfg(all(test, sumeragi_core_mutation = "HC10"))]
    {
        let _ = bytes;
        return Ok(());
    }
    #[cfg(not(all(test, sumeragi_core_mutation = "HC10")))]
    norito::core::classify_decode_attempt(|| norito::core::reserve_decode_allocation(bytes))
        .map_err(|original| {
            original
                .into_local_refusal()
                .expect("allocation admission captures its actual enclosing refusal")
                .into()
        })
}

fn query_chain_failure(
    error: ExecutionAttemptError<ChainReadError>,
) -> ExecutionAttemptError<QueryExecutionFail> {
    error.map_rejection(|error| QueryExecutionFail::Conversion(error.to_string()))
}

// Resource locality was established by the verifier's original scratch admission or
// codec producer. Do not rediscover it from the projected QueryExecutionFail.
pub(super) fn verification_attempt_failure(
    error: VerificationReadError,
) -> ExecutionAttemptError<QueryExecutionFail> {
    match error {
        VerificationReadError::Deferred(original) => ExecutionAttemptError::Deferred(original),
        VerificationReadError::Source(error) => {
            ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(error.to_string()))
        }
    }
}

#[cfg(test)]
mod allocation_tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };

    fn pair_chain() -> CertifiedTestChain {
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000))
            .expect("genuine State-tip fixture");
        for _ in 0..4 {
            chain.commit(Vec::new());
        }
        chain
    }

    #[test]
    fn snapshot_pair_reopens_both_durable_frames_after_a_successful_read() {
        for damaged in [2, 3] {
            let mut chain =
                CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
            chain.commit(Vec::new());
            // Keep the exact published view at height 2. Its Kura will also
            // hold the certified successor, as on a restored snapshot.
            let state = Arc::clone(chain.state());
            let view = state.view();
            let context = CertifiedChain::new(&view).unwrap().verification_context();
            let expected_parent = chain.committed(2).id();
            chain.commit(Vec::new());
            let successor = chain.committed(3);
            let hash = successor.block_hash();
            assert_eq!(view.height(), 2);
            assert!(matches!(
                CertifiedChain::certified_taira_snapshot_pair(&view, hash),
                Err(ExecutionAttemptError::Rejected(_))
            ));
            assert!(matches!(
                context.certify_snapshot_pair(&view, chain.genesis().hash()),
                Err(ExecutionAttemptError::Rejected(_))
            ));
            let (parent, certified) = context.certify_snapshot_pair(&view, hash).unwrap();
            assert_eq!(parent.id(), expected_parent);
            assert_eq!(certified.id(), successor.id());
            drop((parent, certified));
            // The cached blocks, header hashes and lengths are all unchanged.
            chain
                .kura()
                .corrupt_native_frame_for_test(NonZeroUsize::new(damaged).unwrap());
            assert!(
                matches!(
                    context.certify_snapshot_pair(&view, hash),
                    Err(ExecutionAttemptError::Rejected(_))
                ),
                "accepted altered durable frame at height {damaged}"
            );
        }
    }

    #[test]
    fn terminal_replay_pair_requires_two_current_originals_and_no_genesis_reread() {
        // Exercise the shared relation with a genuine signed fixture context.
        // A local test chain has no authority to select the Taira reader.
        let chain = pair_chain();
        let view = chain.state().view();
        assert!(matches!(
            CertifiedChain::certified_taira_replay_tip(&view),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        let context = CertifiedChain::new(&view).unwrap().verification_context();
        let tip = chain.height();
        let expected = chain.committed(tip).id();
        // Keep the durable indexes and commit marker intact so each
        // corruption probes only the physical frame the reader requests.
        chain
            .kura()
            .corrupt_native_frame_for_test(NonZeroUsize::MIN);
        assert!(CertifiedChain::new(&view).is_err());

        for last_archived in [tip - 1, tip, u64::MAX] {
            let (result, reads) = relation_counts::measure(|| {
                context.certify_current_replay_pair(&view, last_archived)
            });
            assert!(matches!(result, Err(ExecutionAttemptError::Rejected(_))));
            assert!(reads.frames.is_empty() && reads.qcs.is_empty());
        }
        for last_archived in [tip - 2, tip - 3] {
            let (result, reads) = relation_counts::measure(|| {
                context.certify_current_replay_pair(&view, last_archived)
            });
            assert_eq!(result.unwrap().id(), expected);
            assert_eq!(reads.frames, [tip, tip - 1]);
            assert_eq!(reads.qcs, [tip]);
        }

        let parent = NonZeroUsize::new(view.height() - 1).unwrap();
        chain.kura().corrupt_native_frame_for_test(parent);
        assert!(matches!(
            context.certify_current_replay_pair(&view, tip - 2),
            Err(ExecutionAttemptError::Rejected(_))
        ));
    }

    #[test]
    fn admitted_parent_pair_retains_exact_original_slots_and_refunds_on_unwind() {
        use std::alloc::Layout;

        // Keep retired fixture cells fixed while checking the reader's
        // exact synchronous refunds from the same State allocation pool.
        let _state_retirement = crossbeam_epoch::pin();
        let chain = pair_chain();
        let view = chain.state().view();
        let reader = CertifiedChain::new_for_parent_service(&view).unwrap();
        let budget = chain.state().ivm_execution_budget();
        let baseline = budget.reserved_bytes();
        let slot_bytes = Layout::array::<CommittedBlock>(1).unwrap().size();
        let shell_bytes = iroha_data_model::block::SharedSignedBlock::allocation_layout().size();
        let original = reader
            .executed_parent_pair_with_finish(
                NonZeroUsize::new(3).unwrap(),
                |_, _| Ok(()),
                |parent, current| {
                    assert!(parent.belongs_to(&budget) && current.belongs_to(&budget));
                    assert_eq!(
                        (parent.slot_bytes(), current.slot_bytes()),
                        (slot_bytes, slot_bytes)
                    );
                    assert!(
                        parent.block().belongs_to(&budget) && current.block().belongs_to(&budget)
                    );
                    assert_eq!(
                        budget.reserved_bytes(),
                        baseline + 2 * (slot_bytes + shell_bytes),
                        "only the two exact receipt slots and their original block shells remain"
                    );
                    Ok(current.block().clone())
                },
            )
            .unwrap();
        assert_eq!(budget.reserved_bytes(), baseline + shell_bytes);
        drop(original);
        assert_eq!(budget.reserved_bytes(), baseline);

        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = reader.executed_parent_pair_with_finish(
                NonZeroUsize::new(3).unwrap(),
                |_, _| Ok(()),
                |parent, current| -> Result<(), ParentServiceError> {
                    assert!(parent.belongs_to(&budget) && current.belongs_to(&budget));
                    assert_eq!(
                        budget.reserved_bytes(),
                        baseline + 2 * (slot_bytes + shell_bytes)
                    );
                    panic!("interrupt original admitted parent completion");
                },
            );
        }));
        assert!(interrupted.is_err());
        assert_eq!(budget.reserved_bytes(), baseline);
        assert!(
            reader
                .parent_service_proposal_original(
                    &chain
                        .kura()
                        .get_block(NonZeroUsize::new(5).unwrap(), &budget)
                        .unwrap()
                        .unwrap(),
                    None,
                )
                .is_ok(),
            "the original source and pool remain usable after unwinding"
        );
        assert_eq!(budget.reserved_bytes(), baseline);
    }

    #[test]
    fn admitted_receipt_refusal_preserves_original_pool_source_and_exact_retry() {
        use std::alloc::Layout;

        // Keep retired fixture cells fixed while checking the reader's
        // exact synchronous refunds from the same State allocation pool.
        let _state_retirement = crossbeam_epoch::pin();
        let chain = pair_chain();
        let budget = chain.state().ivm_execution_budget();
        let block = chain
            .kura()
            .get_block(NonZeroUsize::new(3).unwrap(), &budget)
            .unwrap()
            .unwrap();
        let original = block.clone();
        let baseline = budget.reserved_bytes();
        let slot_bytes = Layout::array::<CommittedBlock>(1).unwrap().size();
        let occupied_bytes = budget
            .limit_bytes()
            .checked_sub(baseline + slot_bytes - 1)
            .unwrap();
        let occupied = budget.try_reserve_bytes(occupied_bytes).unwrap();
        let expected: ExecutionDeferred = budget.try_reserve_bytes(slot_bytes).unwrap_err().into();
        let mut validation = EpochValidationScope::new();
        let refused = AdmittedCommittedBlock::read(
            block.clone(),
            3,
            chain.root_scope(),
            &mut validation,
            &budget,
        );
        let Err(ExecutionAttemptError::Deferred(actual)) = refused else {
            panic!("the exact original receipt slot must refuse before decoding")
        };
        assert_eq!(actual.allocation_refusal(), expected.allocation_refusal());
        assert_eq!(budget.reserved_bytes(), baseline + occupied_bytes);
        assert!(iroha_data_model::block::SharedSignedBlock::ptr_eq(
            &block, &original
        ));
        drop(occupied);
        assert_eq!(budget.reserved_bytes(), baseline);
        let receipt = AdmittedCommittedBlock::read(
            block.clone(),
            3,
            chain.root_scope(),
            &mut validation,
            &budget,
        )
        .expect("retry uses the original source and released original pool");
        assert!(receipt.belongs_to(&budget));
        assert_eq!(receipt.slot_bytes(), slot_bytes);
        assert_eq!(
            budget.reserved_bytes(),
            baseline + slot_bytes,
            "the temporary result slot retires after transfer into the original receipt"
        );
        assert!(iroha_data_model::block::SharedSignedBlock::ptr_eq(
            receipt.block(),
            &original
        ));
        let owned = receipt.into_owned();
        assert_eq!(
            budget.reserved_bytes(),
            baseline,
            "consuming the original receipt reclaims its empty backing before refund"
        );
        assert!(iroha_data_model::block::SharedSignedBlock::ptr_eq(
            owned.block(),
            &original
        ));
        assert_eq!(owned.height(), 3);
        drop(owned);
        assert_eq!(budget.reserved_bytes(), baseline);
    }

    #[test]
    fn admitted_result_slot_refusal_releases_receipt_and_retries_original_frame() {
        use std::alloc::Layout;

        // Keep retired fixture cells fixed while checking the reader's
        // exact synchronous refunds from the same State allocation pool.
        let _state_retirement = crossbeam_epoch::pin();
        let chain = pair_chain();
        let budget = chain.state().ivm_execution_budget();
        let block = chain
            .kura()
            .get_block(NonZeroUsize::new(3).unwrap(), &budget)
            .unwrap()
            .unwrap();
        let baseline = budget.reserved_bytes();
        let receipt_bytes = Layout::array::<CommittedBlock>(1).unwrap().size();
        let result_bytes = Layout::array::<CertifiedResultV1>(1).unwrap().size();
        let occupied_bytes = budget
            .limit_bytes()
            .checked_sub(baseline + receipt_bytes + result_bytes - 1)
            .unwrap();
        let occupied = budget.try_reserve_bytes(occupied_bytes).unwrap();
        let expected = budget
            .try_reserve_bytes(receipt_bytes + result_bytes)
            .unwrap_err();
        let iroha_allocation::AllocationRefusal::Capacity {
            release: expected_release,
            ..
        } = expected
        else {
            panic!("the unchanged original pool has temporary capacity occupied")
        };
        let mut validation = EpochValidationScope::new();
        let refused = AdmittedCommittedBlock::read(
            block.clone(),
            3,
            chain.root_scope(),
            &mut validation,
            &budget,
        );
        let Err(ExecutionAttemptError::Deferred(actual)) = refused else {
            panic!("the complete result slot must refuse before its decoder starts")
        };
        let Some(iroha_allocation::AllocationRefusal::Capacity {
            requested_bytes,
            reserved_bytes,
            limit_bytes,
            release,
        }) = actual.allocation_refusal()
        else {
            panic!("retain the actual original result allocation refusal")
        };
        assert_eq!(*requested_bytes, result_bytes);
        assert_eq!(*reserved_bytes, baseline + occupied_bytes + receipt_bytes);
        assert_eq!(*limit_bytes, budget.limit_bytes());
        assert_eq!(
            release, &expected_release,
            "result refusal retains the original pre-reclamation release observation"
        );
        assert_eq!(
            budget.reserved_bytes(),
            baseline + occupied_bytes,
            "the still-empty receipt backing retires when its result slot refuses"
        );
        drop(occupied);
        assert_eq!(budget.reserved_bytes(), baseline);
        let receipt = AdmittedCommittedBlock::read(
            block.clone(),
            3,
            chain.root_scope(),
            &mut validation,
            &budget,
        )
        .unwrap();
        assert!(receipt.belongs_to(&budget));
        assert_eq!(budget.reserved_bytes(), baseline + receipt_bytes);
        assert!(iroha_data_model::block::SharedSignedBlock::ptr_eq(
            receipt.block(),
            &block
        ));
        drop(receipt);
        assert_eq!(budget.reserved_bytes(), baseline);
    }

    fn pair_identity<V: StateReadOnly + ?Sized>(
        reader: &CertifiedChain<'_, V>,
        target: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<(Hash32, Hash32), ParentServiceError> {
        reader
            .executed_parent_pair(target, before_read)
            .map(|(parent, current)| (parent.core_hash(), current.core_hash()))
    }

    #[test]
    fn parent_pair_completion_preserves_full_tip_walk_and_value_reader_parity() {
        let chain = pair_chain();
        let view = chain.state().view();
        let reader = CertifiedChain::new_for_parent_service(&view).unwrap();
        let target = NonZeroUsize::new(3).unwrap();
        let mut original_charges = Vec::new();
        let (original, original_counts) = relation_counts::measure(|| {
            pair_identity(&reader, target, |work, bytes| {
                original_charges.push((work, bytes));
                Ok(())
            })
        });
        let mut completed_charges = Vec::new();
        let (completed, completed_counts) = relation_counts::measure(|| {
            reader.executed_parent_pair_with_finish(
                target,
                |work, bytes| {
                    completed_charges.push((work, bytes));
                    Ok(())
                },
                |parent, current| {
                    assert_eq!((parent.height(), current.height()), (2, 3));
                    Ok((parent.core_hash(), current.core_hash()))
                },
            )
        });
        assert_eq!(completed.unwrap(), original.unwrap());
        assert_eq!(original_counts.frames, [5, 4, 3, 2]);
        assert_eq!(completed_counts.frames, original_counts.frames);
        assert!(original_counts.qcs.is_empty() && completed_counts.qcs.is_empty());
        assert_eq!(completed_charges, original_charges);
        assert_eq!(completed_charges.len(), 4);
    }

    #[test]
    fn parent_pair_completion_preserves_each_source_refusal_without_invoking_finish() {
        let chain = pair_chain();
        let view = chain.state().view();
        let reader = CertifiedChain::new_for_parent_service(&view).unwrap();
        let target = NonZeroUsize::new(3).unwrap();
        let budget = iroha_allocation::AllocationBudget::new(1);
        let occupied = budget.try_reserve_bytes(1).unwrap();
        let refusal = budget.try_reserve_bytes(1).unwrap_err();
        for refused_at in 0..4 {
            let mut original_reads = 0;
            let original = pair_identity(&reader, target, |_, _| {
                let index = original_reads;
                original_reads += 1;
                if index == refused_at {
                    Err(ExecutionAttemptError::Deferred(refusal.clone().into()))
                } else {
                    Ok(())
                }
            });
            let mut completed_reads = 0;
            let mut invoked = false;
            let (completed, counts) = relation_counts::measure(|| {
                reader.executed_parent_pair_with_finish(
                    target,
                    |_, _| {
                        let index = completed_reads;
                        completed_reads += 1;
                        if index == refused_at {
                            Err(ExecutionAttemptError::Deferred(refusal.clone().into()))
                        } else {
                            Ok(())
                        }
                    },
                    |_, _| {
                        invoked = true;
                        Ok(())
                    },
                )
            });
            assert_eq!(completed_reads, original_reads);
            assert_eq!(completed_reads, refused_at + 1);
            assert_eq!(counts.frames.len(), refused_at);
            assert!(counts.qcs.is_empty());
            assert!(!invoked);
            let Err(ParentServiceError::Deferred(original)) = original else {
                panic!("original source refusal")
            };
            let Err(ParentServiceError::Deferred(completed)) = completed else {
                panic!("completion source refusal")
            };
            assert_eq!(
                completed.allocation_refusal(),
                original.allocation_refusal()
            );
            assert_eq!(completed.allocation_refusal(), Some(&refusal));

            let mut original_reads = 0;
            let original = pair_identity(&reader, target, |_, _| {
                let index = original_reads;
                original_reads += 1;
                if index == refused_at {
                    Err(ExecutionAttemptError::Rejected(
                        QueryExecutionFail::GasBudgetExceeded,
                    ))
                } else {
                    Ok(())
                }
            });
            let mut completed_reads = 0;
            let mut invoked = false;
            let (completed, counts) = relation_counts::measure(|| {
                reader.executed_parent_pair_with_finish(
                    target,
                    |_, _| {
                        let index = completed_reads;
                        completed_reads += 1;
                        if index == refused_at {
                            Err(ExecutionAttemptError::Rejected(
                                QueryExecutionFail::GasBudgetExceeded,
                            ))
                        } else {
                            Ok(())
                        }
                    },
                    |_, _| {
                        invoked = true;
                        Ok(())
                    },
                )
            });
            assert_eq!(completed_reads, original_reads);
            assert_eq!(completed_reads, refused_at + 1);
            assert_eq!(counts.frames.len(), refused_at);
            assert!(counts.qcs.is_empty());
            assert!(!invoked);
            let Err(ParentServiceError::Source(original)) = original else {
                panic!("original source rejection")
            };
            let Err(ParentServiceError::Source(completed)) = completed else {
                panic!("completion source rejection")
            };
            assert_eq!(original, QueryExecutionFail::GasBudgetExceeded);
            assert_eq!(completed, original);
        }
        assert_eq!(budget.reserved_bytes(), 1);
        drop(occupied);
        assert!(budget.try_reserve_bytes(1).is_ok());
    }

    #[test]
    fn parent_pair_completion_releases_receipts_after_transferring_exact_source_owner() {
        // Keep retired fixture cells fixed while checking the reader's
        // exact synchronous refunds from the same State allocation pool.
        let _state_retirement = crossbeam_epoch::pin();
        let chain = pair_chain();
        let view = chain.state().view();
        let reader = CertifiedChain::new_for_parent_service(&view).unwrap();
        let budget = chain.state().ivm_execution_budget();
        let baseline = budget.reserved_bytes();
        let original = reader
            .executed_parent_pair_with_finish(
                NonZeroUsize::new(3).unwrap(),
                |_, _| Ok(()),
                |parent, current| {
                    assert!(parent.block().belongs_to(&budget));
                    let original = current.block().clone();
                    assert!(iroha_data_model::block::SharedSignedBlock::ptr_eq(
                        &original,
                        current.block(),
                    ));
                    Ok(original)
                },
            )
            .unwrap();
        assert!(original.belongs_to(&budget));
        assert_eq!(
            budget.reserved_bytes(),
            baseline + iroha_data_model::block::SharedSignedBlock::allocation_layout().size(),
            "all source and receipt owners except the exact transferred current block retire"
        );
        drop(original);
        assert_eq!(budget.reserved_bytes(), baseline);
    }

    #[test]
    fn parent_proposal_completion_retries_original_decoder_refusal_and_copies_exact_qc() {
        let chain = pair_chain();
        let view = chain.state().view();
        let reader = CertifiedChain::new_for_parent_service(&view).unwrap();
        let parent = chain
            .kura()
            .get_block(
                NonZeroUsize::new(5).unwrap(),
                &chain.state().ivm_execution_budget(),
            )
            .unwrap()
            .unwrap();
        let refused = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 128),
            || {
                reader.parent_service_proposal_original(
                    &parent,
                    chain.state().pipeline_parallelism().pool(),
                )
            },
        );
        assert!(matches!(refused, Err(ParentServiceError::Deferred(_))));
        let (original, counts) = relation_counts::measure(|| {
            reader
                .parent_service_proposal_original(
                    &parent,
                    chain.state().pipeline_parallelism().pool(),
                )
                .unwrap()
        });
        assert_eq!(
            original.as_slice(),
            parent.commit_certificate().unwrap().commit_qc()
        );
        assert_eq!(counts.frames, [5, 4]);
        assert_eq!(counts.qcs, [5]);
    }

    #[test]
    fn parent_service_verification_retains_original_allocation_release_owner() {
        let budget = iroha_allocation::AllocationBudget::new(1);
        let occupied = budget.try_reserve_bytes(1).unwrap();
        let refusal = budget.try_reserve_bytes(1).unwrap_err();
        let expected: ExecutionDeferred = refusal.clone().into();
        let error = parent_verification_source(VerificationReadError::Deferred(refusal.into()));
        assert!(
            matches!(error, ParentServiceError::Deferred(actual) if actual.allocation_refusal() == expected.allocation_refusal())
        );
        assert_eq!(budget.reserved_bytes(), 1);
        drop(occupied);
        let retry = budget
            .try_reserve_bytes(1)
            .expect("the original pool admits a retry after release");
        assert_eq!(budget.reserved_bytes(), 1);
        drop(retry);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn state_certificate_maps_local_scratch_refusal_without_source_invalidity() {
        let original = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 16, 128),
            || query_scratch_admission(17),
        )
        .unwrap_err();
        let expected = original
            .decode_refusal()
            .expect("actual scratch refusal")
            .clone();
        assert_eq!(
            expected.resource_error(),
            norito::core::DecodeResourceError::TotalAllocationExceeded {
                attempted: 17,
                limit: 16
            }
        );
        let ExecutionAttemptError::Deferred(original) =
            verification_attempt_failure(VerificationReadError::Deferred(original))
        else {
            panic!("scratch refusal must defer locally");
        };
        assert_eq!(
            original.reason(),
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity
        );
        assert_eq!(original.phase(), None);
        assert!(original.allocation_refusal().is_none());
        assert_eq!(original.decode_refusal(), Some(&expected));
        assert!(original.verification_refusal().is_none());
        let returned = ExecutionDeferred::try_from_vm_error(original.into_vm_error()).unwrap();
        assert_eq!(returned.decode_refusal(), Some(&expected));
        query_scratch_admission(17).expect("same demand after original scope retirement");
    }
}

/// A local original-source refusal or an invalid consensus-carried parent proof.
#[derive(Debug, thiserror::Error)]
pub enum ParentServiceError {
    /// The consensus-carried proof failed verification.
    #[error("invalid parent service proof: {0}")]
    Invalid(String),
    /// The original proposal or its authenticated ancestry could not be read.
    #[error("parent service original source is unavailable: {0}")]
    Source(QueryExecutionFail),
    /// The native chain reader could not supply a required decision.
    #[error("parent service native source: {0}")]
    NativeSource(ChainReadError),
    /// A local resource limit prevented verification on this attempt.
    #[error("parent service authentication deferred: {0}")]
    Deferred(crate::execution_attempt::ExecutionDeferred),
}

/// An authenticated, proposal-bound parent participation decision.
/// Only the original State-tip reader constructs it; it has no wire constructor.
pub struct VerifiedParentService {
    proposal: HashOf<IrohaHeader>,
    height: u64,
    timestamp_ms: u64,
    signers: RetainedSigners,
}

impl VerifiedParentService {
    pub(crate) fn require_proposal(
        &self,
        proposal: &SignedBlock,
    ) -> Result<(), ParentServiceError> {
        if self.proposal != parent_service_proposal_hash(proposal)?
            || self.height.checked_add(1) != Some(proposal.header().height().get())
        {
            return Err(ParentServiceError::Invalid(
                "verified participation belongs to another proposal".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn height(&self) -> u64 {
        self.height
    }

    pub(crate) fn timestamp_ms(&self) -> u64 {
        self.timestamp_ms
    }

    pub(crate) fn contains_signer(&self, peer: &iroha_model_base::peer::PeerId) -> bool {
        self.signers.contains(peer)
    }

    #[cfg(test)]
    pub(crate) fn signer_keys(&self) -> impl Iterator<Item = &iroha_crypto::PublicKey> {
        self.signers.keys()
    }
}

fn parent_source_failure(error: impl std::fmt::Display) -> ParentServiceError {
    ParentServiceError::Source(QueryExecutionFail::Conversion(error.to_string()))
}

fn parent_proof_decode_failure(error: norito::core::DecodeAttemptError) -> ParentServiceError {
    match crate::execution_attempt::canonical_decode_attempt_error(error, |error| error.to_string())
    {
        crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
            ParentServiceError::Deferred(reason)
        }
        crate::execution_attempt::ExecutionAttemptError::Rejected(reason) => {
            ParentServiceError::Invalid(reason)
        }
    }
}

/// Bind custody to the checked original proposal, including after authenticated lane expansion.
fn parent_service_proposal_hash(
    proposal: &SignedBlock,
) -> Result<HashOf<IrohaHeader>, ParentServiceError> {
    if cfg!(all(test, sumeragi_core_mutation = "HC487")) {
        return Ok(proposal.hash());
    }
    norito::core::classify_decode_attempt(|| proposal.canonical_resultless_header())
        .map(|header| header.hash())
        .map_err(parent_proof_decode_failure)
}

fn parent_source_attempt(
    error: crate::execution_attempt::ExecutionAttemptError<QueryExecutionFail>,
) -> ParentServiceError {
    match error {
        crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
            ParentServiceError::Source(error)
        }
        crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
            ParentServiceError::Deferred(reason)
        }
    }
}

fn parent_verification_source(error: VerificationReadError) -> ParentServiceError {
    match error {
        VerificationReadError::Deferred(reason) => ParentServiceError::Deferred(reason),
        error => parent_source_failure(error),
    }
}

impl<'v, V: StateReadOnly + ?Sized> CertifiedChain<'v, V> {
    /// Signed genesis source and its resource refusal remain in the same attempt.
    pub(crate) fn new_for_parent_service(view: &'v V) -> Result<Self, ParentServiceError> {
        let genesis = view
            .canonical_history()
            .block_with_admission(NonZeroUsize::new(1).expect("genesis is nonzero"), |_, _| {
                Ok(())
            })
            .map_err(parent_source_attempt)?;
        Self::from_genesis(ChainSource::State(view), genesis).map_err(|error| {
            parent_source_attempt(
                error.map_rejection(|error| QueryExecutionFail::Conversion(error.to_string())),
            )
        })
    }

    #[cfg(test)]
    fn executed_parent_pair(
        &self,
        target: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<(CommittedBlock, CommittedBlock), ParentServiceError> {
        self.executed_parent_pair_with_finish(target, before_read, |parent, current| {
            Ok((parent.into_owned(), current.into_owned()))
        })
    }

    // Retain only two small original-pool owners while the complete ancestry decoder runs.
    // Their exact backing remains charged until completion, rejection or unwinding retires it.
    fn executed_parent_pair_with_finish<Output>(
        &self,
        target: NonZeroUsize,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
        finish: impl FnOnce(
            AdmittedCommittedBlock,
            AdmittedCommittedBlock,
        ) -> Result<Output, ParentServiceError>,
    ) -> Result<Output, ParentServiceError> {
        let predecessor = target
            .get()
            .checked_sub(1)
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| ParentServiceError::Invalid("genesis has no native quorum".into()))?;
        let ChainSource::State(view) = &self.source else {
            return Err(parent_source_failure(
                "parent proof requires original State authority",
            ));
        };
        let mut parent = None;
        let mut current = None;
        view.canonical_history()
            .for_parent_service()
            .visit_executed_backwards_admitted_until(predecessor, target, before_read, |receipt| {
                if receipt.height() == target.get() as u64 {
                    current = Some(receipt);
                } else {
                    parent = Some(receipt);
                }
                Ok(core::ops::ControlFlow::Continue(()))
            })
            .map_err(parent_source_attempt)?;
        let parent =
            parent.ok_or_else(|| parent_source_failure("authenticated predecessor absent"))?;
        let current =
            current.ok_or_else(|| parent_source_failure("authenticated parent absent"))?;
        finish(parent, current)
    }

    /// Select one genuinely verified local certificate as a proposal input.
    /// Different valid subsets produce different next proposals; execution must
    /// authenticate the offered bytes and never reread this local certificate.
    pub(crate) fn parent_service_proposal_original(
        &self,
        parent: &SignedBlock,
        workers: Option<std::sync::Arc<rayon::ThreadPool>>,
    ) -> Result<iroha_data_model::consensus::NposParentServiceCommitQc, ParentServiceError> {
        let height = usize::try_from(parent.header().height().get())
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| {
                ParentServiceError::Invalid("parent height is not addressable".into())
            })?;
        self.executed_parent_pair_with_finish(
            height,
            |_, _| Ok(()),
            |predecessor, original_parent| {
                self.finish_parent_service_proposal_original(
                    parent,
                    &predecessor,
                    &original_parent,
                    workers,
                )
            },
        )
    }

    // Full receipt verification and QC ownership begin after ancestry decoding returns.
    // The predecessor, target, certificate and protocol-bound checks retain their order.
    fn finish_parent_service_proposal_original(
        &self,
        parent: &SignedBlock,
        predecessor: &CommittedBlock,
        original_parent: &AdmittedCommittedBlock,
        workers: Option<std::sync::Arc<rayon::ThreadPool>>,
    ) -> Result<iroha_data_model::consensus::NposParentServiceCommitQc, ParentServiceError> {
        let _certificate = self
            .verification_context()
            .prepare_executed_successor(
                predecessor,
                original_parent,
                &self
                    .original_execution_budget()
                    .map_err(parent_verification_source)?,
                workers,
                Some(&original_parent.1),
            )
            .map_err(parent_verification_source)?;
        check_parent_service_original(parent, original_parent)?;
        // Initial-input reader only: production assembly retains this continuation in
        // ParentServicePreparation before any queue lease. This reader uses the same paid
        // destination kernel but retires its single attempt if it returns a refusal.
        let budget = self
            .original_execution_budget()
            .map_err(parent_verification_source)?;
        let mut copy = parent_service_copy::ParentServiceCopyPreparation::default();
        copy.prepare(original_parent.block(), &budget)?;
        copy.get(original_parent.block(), &budget)
    }

    /// Authenticate the common parent participation input against the captured
    /// original execution tip. The offered QC supplies no authority or source.
    #[cfg(test)]
    pub(crate) fn authenticate_parent_service(
        &self,
        proposal: &SignedBlock,
        preparation: &mut ParentServicePreparation,
        before_read: impl FnMut(u64, u64) -> Result<(), ExecutionAttemptError<QueryExecutionFail>>,
    ) -> Result<Option<VerifiedParentService>, ParentServiceError> {
        proposal
            .validate_proposal_commitments()
            .map_err(|error| ParentServiceError::Invalid(error.clone()))?;
        let height = proposal.header().height().get();
        let offered = proposal
            .npos_consensus_effects()
            .and_then(|effects| effects.parent_service_commit_qc.as_deref());
        if height <= 2 {
            if offered.is_some() {
                return Err(ParentServiceError::Invalid(
                    "genesis has no native parent service certificate".into(),
                ));
            }
            return Ok(None);
        }
        let offered = offered.ok_or_else(|| {
            ParentServiceError::Invalid("proposal omits its parent service original".into())
        })?;
        if offered.is_empty()
            || offered.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
        {
            return Err(ParentServiceError::Invalid(
                "parent service original exceeds the protocol bound".into(),
            ));
        }
        let target = usize::try_from(height - 1)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| {
                ParentServiceError::Invalid("parent height is not addressable".into())
            })?;
        self.executed_parent_pair_with_finish(target, before_read, |parent, current| {
            self.verify_parent_service_at(proposal, &parent, &current, preparation)
        })
    }

    /// Private relation after an original-tip walk; tests retain genuine executed receipts.
    #[cfg(test)]
    pub(super) fn verify_parent_service_at(
        &self,
        proposal: &SignedBlock,
        parent: &CommittedBlock,
        current: &CommittedBlock,
        prepared: &mut ParentServicePreparation,
    ) -> Result<Option<VerifiedParentService>, ParentServiceError> {
        if proposal.header().prev_block_hash() != Some(current.block_hash()) {
            return Err(ParentServiceError::Invalid(
                "proposal does not extend the authenticated parent".into(),
            ));
        }
        let budget = self
            .original_execution_budget()
            .map_err(parent_verification_source)?;
        prepared.offered_qc.prepare(proposal, &budget)?;
        let qc = prepared.offered_qc.get(proposal, &budget)?;
        let authority = self
            .executed_successor_authority(parent, current)
            .map_err(parent_verification_source)?;
        verify_parent_service_relation(
            parent,
            current,
            qc,
            authority.projection(),
            self.verification_context(),
        )?;
        let ChainSource::State(view) = &self.source else {
            return Err(parent_source_failure(
                "parent service requires original State authority",
            ));
        };
        prepared
            .signers
            .prepare(*view, proposal, parent, current, qc)?;
        Ok(Some(verified_parent_service(
            proposal,
            current,
            prepared.signers.get(*view, proposal, parent, current, qc)?,
        )?))
    }
}

fn check_parent_service_original(
    parent: &SignedBlock,
    original_parent: &CommittedBlock,
) -> Result<(), ParentServiceError> {
    if original_parent.block_hash() != parent.hash() {
        return Err(ParentServiceError::Invalid(
            "assembly parent differs from original executed parent".into(),
        ));
    }
    let original = original_parent
        .block()
        .commit_certificate()
        .ok_or_else(|| parent_source_failure("executed parent has no local certificate"))?
        .commit_qc();
    if original.is_empty()
        || original.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
    {
        return Err(ParentServiceError::Invalid(
            "parent service original exceeds the protocol bound".into(),
        ));
    }
    Ok(())
}

fn verify_parent_service_relation(
    parent: &dyn ParentServiceBlock,
    current: &dyn ParentServiceBlock,
    qc: &Qc,
    authority: AuthorityRef<'_>,
    context: PrefixVerifierContext,
) -> Result<(), ParentServiceError> {
    if current.root_scope() != context.root_scope {
        return Err(parent_source_failure(
            "parent-service scope differs from authenticated genesis",
        ));
    }
    check_result_scope_identity(
        current.height(),
        current.active_result(),
        context.root_scope,
    )
    .map_err(|error| ParentServiceError::Invalid(error.to_string()))?;
    let header = current
        .header()
        .ok_or_else(|| parent_source_failure("parent-service consensus header is absent"))?;
    context
        .verify_commit_qc_identity(
            current.height(),
            header,
            current.core_hash(),
            current.result(),
            authority,
            qc,
        )
        .map_err(|error| ParentServiceError::Invalid(error.to_string()))?;
    verify_service_boundary(current, parent, authority).map_err(parent_source_failure)?;
    Ok(())
}

fn verified_parent_service(
    proposal: &SignedBlock,
    current: &dyn parent_service_context::ParentServiceCurrent,
    signers: RetainedSigners,
) -> Result<VerifiedParentService, ParentServiceError> {
    Ok(VerifiedParentService {
        proposal: parent_service_proposal_hash(proposal)?,
        height: current.height(),
        timestamp_ms: current.block_time_ms(),
        signers,
    })
}

impl ParentServicePreparation {
    /// Borrow the genuine original local certificate only after complete native verification.
    pub(crate) fn proposal_original(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
    ) -> Result<iroha_data_model::consensus::NposParentServiceCommitQc, ParentServiceError> {
        self.require_producer_relation(view, parent)?;
        let original = self.native_current()?;
        self.producer_copy
            .get(original.block(), &view.execution_budget())
    }
    // Native verification, captured cut and concrete proposal relation precede every lend.
    fn require_producer_relation(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        parent: &SignedBlock,
    ) -> Result<(), ParentServiceError> {
        self.require_complete(view, parent.header().height().get())?;
        self.check_producer_relation(parent)
    }
    /// Prepare the original QC and complete paid signer graph before a disposable overlay.
    ///
    /// Its first check, the header's commitments, is the node driver's first read of an
    /// input's identity (the Merkle root over the external entrypoints). It reads them only
    /// when `inputs`, the block's gate over this proposal's signed inputs, covers every one
    /// (`specs/account_id_commitment.md` section 9.4, D2); otherwise it compares every other
    /// commitment and hashes no input.
    pub(crate) fn prepare_proposal_qc(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        proposal: &SignedBlock,
        inputs: Option<&crate::tx::BlockInputsChecked<'_>>,
    ) -> Result<(), ParentServiceError> {
        crate::block::ValidBlock::validate_proposal_commitments_after_gate(proposal, inputs)
            .map_err(ParentServiceError::Invalid)?;
        let height = proposal
            .header()
            .height()
            .get()
            .checked_sub(1)
            .ok_or_else(|| {
                ParentServiceError::Invalid("parent height is not addressable".into())
            })?;
        self.require_complete(view, height)?;
        let (_, current, _, _, _) = self.service_inputs();
        if proposal.header().prev_block_hash() != Some(current.block_hash()) {
            return Err(ParentServiceError::Invalid(
                "proposal does not extend the authenticated parent".into(),
            ));
        }
        let offered = proposal
            .npos_consensus_effects()
            .and_then(|effects| effects.parent_service_commit_qc.as_ref())
            .ok_or_else(|| {
                ParentServiceError::Invalid("proposal omits its parent service original".into())
            })?;
        if offered.is_empty()
            || offered.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
        {
            return Err(ParentServiceError::Invalid(
                "parent service original exceeds the protocol bound".into(),
            ));
        }
        self.offered_qc
            .prepare(proposal, &view.execution_budget())?;
        self.prepare_signers(view, proposal)
    }
    /// [`Self::prepare_proposal_qc`] for the original proposal as received, which never
    /// carries merged entrypoints; the lanes merge refuses that shape with the same reason.
    /// It is refused first: the projection would rebuild the Merkle root over the retained
    /// prefix and so hash inputs the block's gate refused (`specs/account_id_commitment.md`
    /// section 9.4, D2). A locally expanded block carries them and is prepared through
    /// [`Self::prepare_proposal_qc`].
    ///
    /// With `evidence`, a proposal whose every input the gate covers also starts its Ed25519
    /// equations on `workers`. They answer nothing here: validation reads them where it reads
    /// every signature verdict, and any refusal on the way there cancels them.
    pub(crate) fn prepare_original_proposal_qc(
        &mut self,
        view: &(impl StateReadOnly + ?Sized),
        proposal: &SignedBlock,
        inputs: Option<&crate::tx::BlockInputsChecked<'_>>,
        workers: Option<&rayon::ThreadPool>,
        evidence: Option<&crate::tx::Ed25519EvidenceContext<'_>>,
    ) -> Result<Option<EarlyEquations>, ParentServiceError> {
        if proposal
            .lane_merge()
            .is_some_and(|section| section.merged_count != 0)
        {
            return Err(ParentServiceError::Invalid(
                "a proposal carries merged entrypoints".into(),
            ));
        }
        let equations = inputs.zip(workers).and_then(|(gate, pool)| {
            let inputs = parent_service_inputs::prepare_identities(proposal, gate, pool, evidence)?;
            EarlyEquations::equations(pool, inputs)
        });
        self.prepare_proposal_qc(view, proposal, inputs)?;
        Ok(equations)
    }
    /// Repeat the proposal comparisons on the execution owner's live input.
    pub(crate) fn authenticate_output(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        owner: &iroha_data_model::block::OutputProposal<'_>,
    ) -> Result<Option<VerifiedParentService>, ParentServiceError> {
        self.authenticate(view, owner.commitments())
    }

    /// Reauthenticate offered bytes against the same retained native cut and exact proposal.
    pub(crate) fn authenticate<'a>(
        &self,
        view: &(impl StateReadOnly + ?Sized),
        input: impl Into<iroha_data_model::block::ProposalCommitments<'a>>,
    ) -> Result<Option<VerifiedParentService>, ParentServiceError> {
        let input = input.into();
        let proposal = input.block();
        proposal
            .validate_proposal_commitments_with(input)
            .map_err(|error| ParentServiceError::Invalid(error.clone()))?;
        let parent_height = proposal
            .header()
            .height()
            .get()
            .checked_sub(1)
            .ok_or_else(|| {
                ParentServiceError::Invalid("parent height is not addressable".into())
            })?;
        let offered = proposal
            .npos_consensus_effects()
            .and_then(|effects| effects.parent_service_commit_qc.as_deref())
            .ok_or_else(|| {
                ParentServiceError::Invalid("proposal omits its parent service original".into())
            })?;
        if offered.is_empty()
            || offered.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
        {
            return Err(ParentServiceError::Invalid(
                "parent service original exceeds the protocol bound".into(),
            ));
        }
        self.require_complete(view, parent_height)?;
        let (parent, current, authority, _, context) = self.service_inputs();
        if proposal.header().prev_block_hash() != Some(current.block_hash()) {
            return Err(ParentServiceError::Invalid(
                "proposal does not extend the authenticated parent".into(),
            ));
        }
        let qc = self.offered_qc.get(proposal, &view.execution_budget())?;
        verify_parent_service_relation(parent, current, qc, authority, context)?;
        Ok(Some(verified_parent_service(
            proposal,
            current,
            self.signers.get(view, proposal, parent, current, qc)?,
        )?))
    }
}

#[cfg(test)]
type ParentServiceAdmissionCallback = Box<dyn FnOnce(&CommittedBlock, &CommittedBlock)>;
#[cfg(test)]
thread_local! {
    static PARENT_SERVICE_ADMISSION_PROBE: std::cell::RefCell<Option<ParentServiceAdmissionCallback>> = const { std::cell::RefCell::new(None) };
}
/// Only observe the actual production admission boundary; no fake refusal is injected.
#[cfg(test)]
pub struct ParentServiceAdmissionProbe;
#[cfg(test)]
impl Drop for ParentServiceAdmissionProbe {
    fn drop(&mut self) {
        PARENT_SERVICE_ADMISSION_PROBE.with(|slot| {
            slot.borrow_mut().take();
        });
    }
}
#[cfg(test)]
pub fn observe_parent_service_admission(
    callback: impl FnOnce(&CommittedBlock, &CommittedBlock) + 'static,
) -> ParentServiceAdmissionProbe {
    PARENT_SERVICE_ADMISSION_PROBE.with(|slot| {
        assert!(
            slot.borrow().is_none(),
            "one original parent-service observer"
        );
        *slot.borrow_mut() = Some(Box::new(callback));
    });
    ParentServiceAdmissionProbe
}
#[cfg(test)]
fn parent_service_admission_probe(parent: &CommittedBlock, current: &CommittedBlock) {
    let callback = PARENT_SERVICE_ADMISSION_PROBE.with(|slot| slot.borrow_mut().take());
    if let Some(callback) = callback {
        callback(parent, current);
    }
}
