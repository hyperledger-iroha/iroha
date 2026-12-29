//! Native verification rooted at the authenticated end of the original Taira archive.
//!
//! The original Taira network changed its block encoding after height A. Heights 1..=A are an
//! archive of predecessor-format decisions, verified contiguously from the pinned signed genesis
//! by [`TairaHistoryV1`](iroha_data_model::sumeragi_finality::taira_history::TairaHistoryV1).
//! They are never decoded as current blocks. A+1 is the first current-format block.
//!
//! [`TairaRoot`] is what that verification leaves behind: the sealed decision at A and the
//! commissioned identity of A+1. It takes the place of signed genesis as the start of a native
//! prefix. The first join still runs the unchanged successor verifier over A+1: parent hash and
//! result, scheduled committee, exact quorum, availability and epoch boundary. A caller cannot
//! supply a height, a header or a committee, and no unaudited archive yields a root.
//!
//! For heights at or below A a current-format reader returns [`ChainReadError::Archived`].

use super::{
    sealed_parent::{AuthorityOwner, SealedParent},
    *,
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::{
    parameter::system::ConsensusMode,
    sumeragi::epoch::ValidatorEpochContextV1,
    sumeragi_finality::{
        ScheduleOutcome, SumeragiFinalityProof,
        pq::TAIRA_CHAIN_ID_V1,
        taira_history::{TairaEncodingBoundaryV1, TairaOriginV1, TairaSourceAnchorV1},
    },
};

/// The sealed archived decision at A and the commissioned first current decision.
#[derive(Clone, Debug)]
pub(crate) struct TairaRoot {
    anchor: Arc<TairaSourceAnchorV1>,
    instance: Hash32,
    first_block: HashOf<IrohaHeader>,
    first_result: Hash32,
    #[cfg(any(test, feature = "iroha-core-tests"))]
    fixture: Option<Arc<ScheduleOutcome>>,
}

impl TairaRoot {
    /// Join the sealed decision to the pinned origin and encoding boundary it was audited under.
    ///
    /// Only a contiguous archive walk issues a [`TairaSourceAnchorV1`], so this takes no raw
    /// proof and no unverified directory.
    pub(super) fn new(
        origin: &TairaOriginV1,
        boundary: &TairaEncodingBoundaryV1,
        anchor: Arc<TairaSourceAnchorV1>,
    ) -> Result<Self, ChainReadError> {
        let network = origin.initial_epoch().network_id;
        if boundary
            .validate(
                network,
                boundary.foundation_height,
                boundary.foundation_block,
            )
            .is_err()
            || anchor.genesis_hash() != origin.header().hash()
            || anchor.network_id() != network
            || anchor.core_header().instance != origin.instance()
            || anchor.height() != boundary.last_archived
            || anchor.block_hash() != boundary.archived_block
            || anchor.result() != boundary.archived_result
        {
            return Err(ChainReadError::ForeignGenesis);
        }
        Ok(Self {
            #[cfg(any(test, feature = "iroha-core-tests"))]
            fixture: fixture::electorate(boundary.current_block),
            anchor,
            instance: origin.instance(),
            first_block: boundary.current_block,
            first_result: Hash32(boundary.current_result),
        })
    }

    /// The root of the archive that a strict startup audit admitted on this Kura.
    ///
    /// `None` only for a store without a configured archive. A configured archive that is
    /// unaudited, uninstalled or different from its pins is an error, never the other path.
    pub(super) fn from_kura(kura: &Kura) -> Result<Option<Self>, ChainReadError> {
        if !kura.has_taira_archive() {
            return Ok(None);
        }
        let foreign = || ChainReadError::ForeignGenesis;
        if kura.checkpoint_prefix_height().is_some() {
            return Err(foreign());
        }
        let origin = kura.taira_origin().ok_or_else(foreign)?;
        let boundary = kura.taira_encoding_boundary().ok_or_else(foreign)?;
        let anchor = kura.taira_archived_parent().ok_or_else(foreign)?;
        Self::new(origin, boundary, Arc::clone(anchor)).map(Some)
    }

    /// Last archived height, A.
    pub(crate) fn last_archived(&self) -> u64 {
        self.anchor.height()
    }

    /// First current-format height, A+1. Boundary validation keeps it representable.
    pub(crate) fn first_current(&self) -> u64 {
        self.last_archived() + 1
    }

    /// Chain instance named by every certificate since the original genesis.
    pub(super) const fn instance(&self) -> Hash32 {
        self.instance
    }

    pub(super) fn genesis_hash(&self) -> HashOf<IrohaHeader> {
        self.anchor.genesis_hash()
    }

    pub(super) fn network_id(&self) -> NetworkId {
        self.anchor.network_id()
    }

    /// Ledger hash, core hash and result of the archived decision A, which A+1 names as parent.
    pub(crate) fn decision(&self) -> (HashOf<IrohaHeader>, Hash32, Hash32) {
        let tip = self.tip();
        (tip.iroha_hash, tip.core_hash, tip.result)
    }

    pub(super) const fn context(&self) -> PrefixVerifierContext {
        PrefixVerifierContext {
            instance: self.instance,
            // A contiguous Taira walk only authenticates global decisions.
            root_scope: SumeragiRootScope::Global,
        }
    }

    /// Refuse an archived height before any reader decodes its frame as a current block.
    pub(super) fn require_current(&self, height: u64) -> Result<(), ChainReadError> {
        if height != 0 && height <= self.last_archived() {
            return Err(ChainReadError::Archived { height });
        }
        Ok(())
    }

    fn schedule(&self) -> &ScheduleOutcome {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        if let Some(electorate) = &self.fixture {
            return electorate;
        }
        &self.anchor.commitment().schedule
    }

    fn tip(&self) -> ParentProjection {
        ParentProjection {
            height: self.anchor.height(),
            iroha_hash: self.anchor.block_hash(),
            core_hash: Hash32(self.anchor.core_hash()),
            result: Hash32(self.anchor.result()),
            root_scope: SumeragiRootScope::Global,
            beacon: ParentBeacon::from_checked(
                self.anchor.commitment(),
                Some(self.anchor.core_header()),
            ),
        }
    }

    pub(super) fn parent(
        &self,
        owner: AuthorityOwner<'_>,
    ) -> Result<SealedParent, ExecutionAttemptError<ChainReadError>> {
        let outcome = self.schedule();
        SealedParent::new(self.tip(), outcome, *outcome.next.params(), owner)
    }

    /// Require the commissioned result when a State's native tip is A+1 itself.
    pub(super) fn check_tip(&self, height: u64, result: Hash32) -> Result<(), ChainReadError> {
        let first = self.first_current();
        if height == first && result != self.first_result {
            return Err(ChainReadError::Discontinuous { height: first });
        }
        Ok(())
    }

    pub(super) fn check_first(&self, original: &CommittedBlock) -> Result<(), ChainReadError> {
        let height = self.first_current();
        if original.height() != height || original.block_hash() != self.first_block {
            return Err(ChainReadError::HeaderMismatch { height });
        }
        if original.result() != self.first_result {
            return Err(ChainReadError::ResultMismatch { height });
        }
        Ok(())
    }

    /// Certify the exact A+1 receipt of an authenticated execution walk against A.
    ///
    /// The walk already bound the receipt to the State's native tip. This supplies the parent
    /// authority that the ordinary walk takes from the parent's current-format body.
    pub(super) fn verify_first_execution(
        &self,
        current: CommittedBlock,
        budget: &AllocationBudget,
    ) -> Result<CertifiedBlock, VerificationReadError> {
        self.check_first(&current)?;
        let parent = CheckedFrameRef {
            parent: self.tip(),
            previous_iroha_hash: None,
            header: None,
            active_result: self.anchor.active_result(),
            schedule: self.schedule(),
            certificate: None,
        };
        let certificate = self
            .context()
            .prepare_projected_successor(parent, &current, budget)?;
        Ok(certificate.into_certified(current))
    }
}

#[cfg(feature = "taira-cut")]
impl TairaRoot {
    /// The root of a private copy that was opened at the cut, before a boundary exists.
    ///
    /// Only [`super::taira_cut::cut_root`] calls this, with the audited decision of such a copy.
    /// `first` is the first current decision that the same copy executed, or A itself while no
    /// such block exists.
    pub(super) fn at_cut(
        origin: &TairaOriginV1,
        anchor: Arc<TairaSourceAnchorV1>,
        first: (HashOf<IrohaHeader>, Hash32),
    ) -> Result<Self, ChainReadError> {
        if anchor.genesis_hash() != origin.header().hash()
            || anchor.network_id() != origin.initial_epoch().network_id
            || anchor.core_header().instance != origin.instance()
        {
            return Err(ChainReadError::ForeignGenesis);
        }
        Ok(Self {
            #[cfg(any(test, feature = "iroha-core-tests"))]
            fixture: fixture::electorate(anchor.block_hash()),
            anchor,
            instance: origin.instance(),
            first_block: first.0,
            first_result: first.1,
        })
    }
}

/// Bind the audited archive to the same hash cut and physical frames that a reader will use.
///
/// `hash_at` is the reader's own zero-based journal. The two archived frames are compared to the
/// fingerprints of the strict audit without being decoded.
///
/// No proof covers this function. [`taira_resume::taira_context`] states the same conditions for
/// the identity, and only that text is pinned.
pub(super) fn checked_root<'h>(
    kura: &Kura,
    chain_id: &ChainId,
    network: &NetworkId,
    hash_at: &dyn Fn(usize) -> Option<&'h HashOf<IrohaHeader>>,
    budget: &AllocationBudget,
) -> Result<Option<TairaRoot>, ExecutionAttemptError<ChainReadError>> {
    let Some(root) = TairaRoot::from_kura(kura)? else {
        return Ok(None);
    };
    let foreign = || ChainReadError::ForeignGenesis;
    let cut = kura.upgrade_checkpoint().ok_or_else(foreign)?;
    let [genesis_wire, archived_wire] = kura.taira_archived_wire_hashes().ok_or_else(foreign)?;
    let origin = kura.taira_origin().ok_or_else(foreign)?;
    let boundary = kura.taira_encoding_boundary().ok_or_else(foreign)?;
    if chain_id.as_ref() != TAIRA_CHAIN_ID_V1
        || network != &root.network_id()
        || boundary
            .validate(*network, cut.height, cut.block_hash)
            .is_err()
    {
        return Err(foreign().into());
    }
    for (height, hash, wire) in [
        (GENESIS_HEIGHT, origin.header().hash(), Some(genesis_wire)),
        (cut.height, cut.block_hash, None),
        (
            root.last_archived(),
            root.anchor.block_hash(),
            Some(archived_wire),
        ),
        (root.first_current(), root.first_block, None),
    ] {
        let index = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(ChainReadError::NotCommitted { height })?;
        if hash_at(index.get() - 1) != Some(&hash)
            || kura.get_durable_block_hash(index) != Some(hash)
        {
            return Err(ChainReadError::NotInView { height }.into());
        }
        if let Some(audited) = wire {
            taira_resume::check_audited_frame(kura, budget, index, hash, audited)?;
        }
    }
    Ok(Some(root))
}

impl<V: StateReadOnly + ?Sized> ChainSource<'_, V> {
    /// The archived root of this source, if its store was adopted from the original network.
    /// A detached frame journal has no store and always starts at signed genesis.
    pub(super) fn taira_root(
        &self,
    ) -> Result<Option<TairaRoot>, ExecutionAttemptError<ChainReadError>> {
        match self {
            Self::State(view) => taira_resume::taira_root(*view),
            Self::Pinned {
                chain_id,
                network,
                hashes,
                kura,
                budget,
                ..
            } => checked_root(kura, chain_id, network, &|index| hashes.get(index), budget),
            Self::Frames { .. } => Ok(None),
        }
    }
}

impl<V: StateReadOnly + ?Sized> CertifiedChain<'_, V> {
    /// The native prefix at A+1, verified against the archived root.
    ///
    /// Later heights replay from here exactly as an ordinary store replays from genesis.
    pub(super) fn taira_native_prefix(
        &self,
    ) -> Result<Option<VerifiedPrefix>, ExecutionAttemptError<ChainReadError>> {
        let Some(root) = self.taira_root() else {
            return Ok(None);
        };
        let mut parent = root.parent(AuthorityOwner::Transient)?;
        let height = root.first_current();
        let original = read_frame_with_validation(
            self.source.block(height)?,
            height,
            self.root_scope,
            &mut parent.validation,
        )?;
        root.check_first(&original)?;
        let prepared = self.verification_context().prepare_advance_source(
            &mut parent.borrowed(),
            CertificateSource::Original(&original),
            None,
            (false, None),
            None,
            None,
        )?;
        Ok(Some(VerifiedPrefix {
            tip: original,
            schedule: prepared.schedule,
            authority: prepared.authority,
            validation: parent.validation,
            proof_source: None,
        }))
    }
}

impl QueryCertifiedChain<'_> {
    /// The archived root as a query cursor at A, before the frame A+1 is verified.
    pub(super) fn taira_query_prefix(
        &self,
        root: &TairaRoot,
    ) -> Result<query_reader::QueryPrefix, ExecutionAttemptError<ChainReadError>> {
        let parent = root.parent(AuthorityOwner::Query)?;
        schedule_custody::check_prefix(&parent.schedule)?;
        Ok(query_reader::QueryPrefix {
            tip: parent.tip,
            wire: None,
            schedule: parent.schedule,
            authority: parent.authority,
            validation: parent.validation,
            proof_source: Some(taira_proof_source(root)),
            portable_successor: None,
            taira_successor: Some((root.first_current(), root.first_block, root.first_result)),
        })
    }
}

/// Start of the local proof-source fence for a cursor rooted at the archived decision A.
///
/// Like the portable start, its zero length marks it as no wire frame, so it can never equal a
/// fence over frames that a current reader decoded.
pub(crate) fn taira_proof_source(root: &TairaRoot) -> Hash {
    let mut identity = [0_u8; 160];
    identity[..32].copy_from_slice(root.anchor.block_hash().as_ref());
    identity[32..64].copy_from_slice(&root.anchor.core_hash());
    identity[64..96].copy_from_slice(&root.anchor.result());
    identity[96..128].copy_from_slice(root.first_block.as_ref());
    identity[128..].copy_from_slice(&root.first_result.0);
    proof_source_append(
        proof_source_start(),
        root.last_archived(),
        0,
        Hash::new(identity),
    )
}

impl CertifiedPrefix {
    /// Start a funded prefix at A+1. The returned receipt is the verified first current block.
    pub(crate) fn from_taira(
        root: &TairaRoot,
        block: iroha_data_model::block::SharedSignedBlock,
        budget: &AllocationBudget,
    ) -> Result<(ChargedBuffer<Self>, CertifiedBlock), ExecutionAttemptError<ChainReadError>> {
        let mut slot = admit_verification_slot::<Self>(budget)?;
        let mut parent = root.parent(AuthorityOwner::Funded(budget))?;
        let mut frame = AdmittedFrameRead::default();
        frame.initialize(
            block,
            root.first_current(),
            SumeragiRootScope::Global,
            &mut parent.validation,
            budget,
        )?;
        root.check_first(frame.committed())?;
        let context = root.context();
        let prepared = context.prepare_advance_source(
            &mut parent.borrowed(),
            CertificateSource::Original(frame.committed()),
            None,
            (false, None),
            Some(budget),
            None,
        )?;
        let mut original = frame.take_committed();
        let committed = original.pop().expect("complete original admitted frame");
        let certified = prepared.certificate.into_certified(committed);
        slot.push_reserved(Self {
            original_budget: Some(budget.clone()),
            instance: context.instance,
            root_scope: context.root_scope,
            prefix: VerifiedPrefix {
                tip: certified.committed().clone(),
                schedule: prepared.schedule,
                authority: prepared.authority,
                validation: parent.validation,
                proof_source: None,
            },
        });
        drop(original);
        Ok((slot, certified))
    }
}

/// The verified archive 1..=A as the start of an offline committee journal.
///
/// This value has no public constructor and no decoder. Obtain it from
/// [`TairaArchiveV1::journal_prefix`](crate::kura::TairaArchiveV1::journal_prefix), which walks
/// the whole archive from the pinned genesis and checks the encoding pins at A and the migration
/// certificate of the four seats. It carries no block body and grants no execution authority.
#[derive(Clone, Debug)]
pub struct TairaJournalPrefixV1 {
    root: TairaRoot,
    // The last epoch boundary at or below A and the staged proof that the walk verified for it.
    selection: Option<Arc<(TairaSourceAnchorV1, SumeragiFinalityProof)>>,
    // World roots published at A and A+1, signed by the electorate of A.
    published: [[u8; 32]; 2],
    // Hash and execution result of A+2, signed by the electorate of A.
    successor: (HashOf<IrohaHeader>, [u8; 32]),
}

impl TairaJournalPrefixV1 {
    /// Seal one completed archive walk. `published` is the certified pair of World roots and
    /// `successor` the certified hash and result of A+2. Both come from the signed facts.
    pub(crate) fn new(
        origin: &TairaOriginV1,
        boundary: &TairaEncodingBoundaryV1,
        anchor: TairaSourceAnchorV1,
        selection: Option<(TairaSourceAnchorV1, SumeragiFinalityProof)>,
        published: [[u8; 32]; 2],
        successor: (HashOf<IrohaHeader>, [u8; 32]),
    ) -> Result<Self, String> {
        let root = TairaRoot::new(origin, boundary, Arc::new(anchor))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            root,
            selection: selection.map(Arc::new),
            published,
            successor,
        })
    }

    /// Last archived height, A. The first journal page starts at A+1.
    #[must_use]
    pub fn last_archived(&self) -> u64 {
        self.root.last_archived()
    }

    /// Original network authenticated by the archive.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        self.root.network_id()
    }

    pub(crate) fn root(&self) -> &TairaRoot {
        &self.root
    }

    /// Require the pinned chain and network of the archive before a journal continues it.
    pub(crate) fn check_network(&self, chain: &ChainId, network: NetworkId) -> Result<(), String> {
        if chain.as_ref() != TAIRA_CHAIN_ID_V1 || network != self.network_id() {
            return Err("committee journal names a chain other than its Taira archive".into());
        }
        Ok(())
    }

    /// Authenticate a committee selection made at the last archived epoch boundary.
    ///
    /// `wire` is the frame that the status response attached. It may be the original frame of
    /// any node, so it is compared to the audited decision and its own quorum is verified.
    pub(crate) fn selecting(
        &self,
        height: u64,
        wire: &[u8],
    ) -> Result<&TairaSourceAnchorV1, ExecutionAttemptError<ChainReadError>> {
        let (anchor, staged) = self
            .selection
            .as_deref()
            .filter(|(anchor, _)| anchor.height() == height)
            .ok_or(ChainReadError::Archived { height })?;
        archived_decision::check_original_frame(self.root.instance(), staged, wire)?;
        Ok(anchor)
    }

    /// Epoch in force at an archived height after the last archived boundary.
    ///
    /// No later boundary exists at or below A, so this is the epoch certified at A.
    pub(crate) fn epoch_after_selection(&self, height: u64) -> Option<&ValidatorEpochContextV1> {
        let boundary = self
            .selection
            .as_deref()
            .map_or(GENESIS_HEIGHT, |(anchor, _)| anchor.height());
        (height > boundary && height <= self.last_archived())
            .then(|| &self.root.anchor.commitment().schedule.current)
    }

    /// Require the commissioned publication on both sides of the format change.
    ///
    /// A+1 executes over the World that the migration published at A, and A+2 over the World
    /// published at A+1. A+2 is also the exact block that the four signed, because another valid
    /// A+2 over the same A+1 has the same parent root.
    /// This is additional to complete native verification of `certified`.
    pub(crate) fn check_publication(&self, certified: &CertifiedBlock) -> Result<(), String> {
        let Some(published) = certified
            .height()
            .checked_sub(self.root.first_current())
            .and_then(|offset| self.published.get(usize::try_from(offset).ok()?))
        else {
            return Ok(());
        };
        let commitment = certified.commitment();
        let schedule = &commitment.schedule;
        if schedule.current.mode != ConsensusMode::Npos
            || schedule
                .boundary
                .as_ref()
                .is_some_and(|boundary| boundary.next.mode != ConsensusMode::Npos)
            || &commitment.execution.parent_world_state_root.0 != published
        {
            return Err("Taira migration published World or NPoS continuity differs".into());
        }
        let (block, result) = self.successor;
        if certified.height() == self.root.first_current().saturating_add(1)
            && (certified.block_hash() != block || certified.result().0 != result)
        {
            return Err("certified Taira A+2 differs from the signed migration facts".into());
        }
        Ok(())
    }
}

/// Substitute electorate for adopted-store fixtures.
///
/// The keys of the real Taira committee are not available to tests, so no test can sign an A+1
/// that the real archive authorizes. A fixture replaces only the schedule that A authorized. The
/// archive walk, the boundary pins and every check of A+1 and later blocks stay the production
/// code. This module does not exist in a release build.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub(crate) mod fixture {
    use super::*;
    use iroha_data_model::sumeragi_finality::taira_history::TairaHistoryV1;
    use std::{
        collections::BTreeMap,
        sync::{Mutex, PoisonError},
    };

    static ELECTORATES: Mutex<BTreeMap<[u8; 32], Arc<ScheduleOutcome>>> =
        Mutex::new(BTreeMap::new());

    /// Select `outcome` for the one fixture boundary that names `first_current`.
    pub(crate) fn substitute(first_current: HashOf<IrohaHeader>, outcome: ScheduleOutcome) {
        ELECTORATES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(*first_current.as_ref(), Arc::new(outcome));
    }

    pub(super) fn electorate(first_current: HashOf<IrohaHeader>) -> Option<Arc<ScheduleOutcome>> {
        ELECTORATES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(first_current.as_ref())
            .cloned()
    }

    /// Let a walk that ends at A expect the committee selected for the boundary's A+1.
    ///
    /// Without an earlier [`substitute`] for that exact block, the walk keeps the real one.
    pub(crate) fn expect_test_committee(
        walk: &mut TairaHistoryV1,
        boundary: &TairaEncodingBoundaryV1,
    ) -> Option<Arc<ScheduleOutcome>> {
        let outcome = electorate(boundary.current_block)
            .filter(|_| walk.tip().0 == boundary.last_archived)?;
        *walk = walk
            .clone()
            .with_test_committee_for_tests(outcome.as_ref().clone());
        Some(outcome)
    }
}
