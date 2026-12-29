//! Continuous native verification with bounded page storage. The walk starts at signed genesis,
//! or at the first current block after the authenticated archive of the original Taira network.
use super::*;
use crate::sumeragi::certified_chain::{
    AdmittedPrefixInitialization, AdmittedPrefixPush, CertifiedBlock, CertifiedPrefix,
    CommittedBlock, TairaJournalPrefixV1,
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope, sumeragi::finality::NativeFinalityFrame,
};

fn decode_frame(
    frame: NativeFinalityFrame<'_>,
    height: u64,
    limits: NativeFinalityLimits,
    budget: &AllocationBudget,
) -> Result<SharedSignedBlock, NativeJournalError> {
    if frame
        .charged_source()
        .is_some_and(|source| !source.belongs_to(budget))
    {
        return Err(NativeJournalError::SourcePool);
    }
    let shell = SharedSignedBlock::reserve(budget)?;
    let block = decode_native_finality_block(frame.wire(), limits)?;
    if block.header().height().get() != height {
        return Err("native history page is not the next contiguous source".into());
    }
    norito::core::reserve_decode_allocation(SharedSignedBlock::allocation_layout().size())
        .map_err(NativeJournalError::DecodeAllocation)?;
    Ok(shell.initialize(block))
}

fn successor(
    prefix: &mut ChargedBuffer<CertifiedPrefix>,
    block: SharedSignedBlock,
    budget: &AllocationBudget,
) -> Result<CertifiedBlock, NativeJournalError> {
    let height = block.header().height().get();
    let parent = prefix
        .as_mut_slice()
        .first_mut()
        .ok_or("uninitialized native prefix")?;
    let step =
        AdmittedPrefixPush::default().complete_with_finish(parent, block, budget, |step| step)?;
    let (verified, anchor) = step.into_parts();
    if anchor.is_some() != (height == 2) {
        return Err("native history missing its unique H2 genesis anchor".into());
    }
    Ok(verified)
}

/// Restoration may start at the second or third phase, but only by
/// replaying the complete suffix following the immutable selection.
pub(super) struct PhaseBase {
    pub(super) height: u64,
    pub(super) max_height: u64,
    prefix: ChargedBuffer<CertifiedPrefix>,
    // Its publication check also covers the second current block, which a phase can carry.
    archive: Option<TairaJournalPrefixV1>,
}

impl PhaseBase {
    pub(super) fn advance(
        &self,
        source: NativeFinalitySource<'_>,
        prior: &CommittedBlock,
        limits: NativeFinalityLimits,
        budget: &AllocationBudget,
    ) -> Result<CommittedBlock, NativeJournalError> {
        source.validate(limits)?;
        if !self.prefix.belongs_to(budget) {
            return Err(NativeJournalError::SourcePool);
        }
        norito::core::with_decode_limits_scope(limits.decode_limits()?, || {
            let base = self
                .prefix
                .as_slice()
                .first()
                .ok_or("missing native selection base")?;
            let mut scratch = base.fork_for_phase()?;
            let mut height = self.height;
            let mut next = None;
            for frame in source.frames() {
                height = height
                    .checked_add(1)
                    .ok_or("native phase height overflow")?;
                let block = decode_frame(frame, height, limits, budget)?;
                let receipt = successor(&mut scratch, block, budget)?;
                if let Some(archive) = &self.archive {
                    archive.check_publication(&receipt)?;
                }
                let receipt = receipt.into_committed();
                if height == prior.height()
                    && (receipt.block_hash() != prior.block_hash()
                        || receipt.core_hash() != prior.core_hash()
                        || receipt.result() != prior.result())
                {
                    return Err("native phase suffix replaces its retained source tip".into());
                }
                next = Some(receipt);
            }
            next.ok_or_else(|| "missing native phase successor".into())
        })
    }
}

/// Private, single-use accumulator. An error consumes the entire pending walk.
pub(crate) struct CommitteeJournal<'a> {
    chain: &'a ChainId,
    network: NetworkId,
    limits: NativeFinalityLimits,
    budget: &'a AllocationBudget,
    max_height: u64,
    prefix: Option<ChargedBuffer<CertifiedPrefix>>,
    height: u64,
    archive: Option<&'a TairaJournalPrefixV1>,
}

impl<'a> CommitteeJournal<'a> {
    /// Per-page and per-block checks run inside this cumulative Norito scope.
    pub(crate) fn history_limits(
        limits: NativeFinalityLimits,
        max_bytes: usize,
    ) -> Result<norito::DecodeLimits, NativeJournalError> {
        limits.validate()?;
        if max_bytes == 0 {
            return Err("missing aggregate history byte limit".into());
        }
        Ok(norito::DecodeLimits::new(
            limits.block_bytes,
            limits.journal_bytes,
            // Each wire byte in the page is an element. Nested decoding of the
            // same block and its certificates charges further elements. Each
            // element is also charged at least once to the allocation counter.
            limits.allocated_bytes,
            limits.allocated_bytes,
            128,
        ))
    }

    pub(crate) fn new(
        chain: &'a ChainId,
        network: NetworkId,
        limits: NativeFinalityLimits,
        budget: &'a AllocationBudget,
        max_blocks: usize,
    ) -> Result<Self, NativeJournalError> {
        let max_height = u64::try_from(max_blocks).map_err(|_| "native history count overflow")?;
        if max_height < 2 {
            return Err("native history count cannot accommodate signed genesis and H2".into());
        }
        limits.validate()?;
        Ok(Self {
            chain,
            network,
            limits,
            budget,
            max_height,
            prefix: None,
            height: 0,
            archive: None,
        })
    }

    /// Continue the authenticated Taira archive. The first frame must be A+1, and
    /// `max_blocks` counts from there.
    pub(crate) fn after_archive(
        chain: &'a ChainId,
        network: NetworkId,
        limits: NativeFinalityLimits,
        budget: &'a AllocationBudget,
        max_blocks: usize,
        archive: &'a TairaJournalPrefixV1,
    ) -> Result<Self, NativeJournalError> {
        archive.check_network(chain, network)?;
        limits.validate()?;
        let height = archive.last_archived();
        let max_height = u64::try_from(max_blocks)
            .ok()
            .filter(|count| *count != 0)
            .and_then(|count| height.checked_add(count))
            .ok_or("native history count cannot accommodate a block after the archive")?;
        Ok(Self {
            chain,
            network,
            limits,
            budget,
            max_height,
            prefix: None,
            height,
            archive: Some(archive),
        })
    }

    /// The caller owns the enclosing cumulative decoder allowance. Page
    /// boundaries confer no authority and can occur between H1 and H2.
    pub(crate) fn append(
        mut self,
        source: NativeFinalitySource<'_>,
        visit: impl FnMut(&CertifiedBlock, &[u8]) -> Result<(), NativeJournalError>,
    ) -> Result<Self, NativeJournalError> {
        self.visit_page(source, visit)?;
        Ok(self)
    }

    // Keep the accumulator small. Only a terminal page needs to return a
    // full receipt. Neither an advancing clock nor an old receipt travels
    // through each iteration of the page loader.
    fn visit_page(
        &mut self,
        source: NativeFinalitySource<'_>,
        mut visit: impl FnMut(&CertifiedBlock, &[u8]) -> Result<(), NativeJournalError>,
    ) -> Result<Option<CertifiedBlock>, NativeJournalError> {
        let limits = self.limits;
        source.validate(limits)?;
        let end = self
            .height
            .checked_add(u64::try_from(source.len()).map_err(|_| "page count overflow")?)
            .ok_or("native history height overflow")?;
        if end > self.max_height {
            return Err("native history exceeds cumulative block count".into());
        }
        let budget = self.budget;
        for frame in source.frames() {
            self.height = self
                .height
                .checked_add(1)
                .ok_or("native history height overflow")?;
            let block = decode_frame(frame, self.height, limits, budget)?;
            let receipt = if let Some(prefix) = self.prefix.as_mut() {
                successor(prefix, block, budget)?
            } else if let Some(archive) = self.archive {
                let (prefix, first) = CertifiedPrefix::from_taira(archive.root(), block, budget)?;
                self.prefix = Some(prefix);
                first
            } else {
                let prefix = AdmittedPrefixInitialization::default().complete(
                    self.chain,
                    self.network,
                    block,
                    budget,
                )?;
                if !prefix
                    .as_slice()
                    .first()
                    .is_some_and(|p| p.root_scope() == SumeragiRootScope::Global)
                {
                    return Err("committee history requires a signed Global genesis".into());
                }
                self.prefix = Some(prefix);
                // Its unsigned result has no certificate, so genesis yields no receipt.
                continue;
            };
            if let Some(archive) = self.archive {
                archive.check_publication(&receipt)?;
            }
            visit(&receipt, frame.wire())?;
            if self.height == end {
                return Ok(Some(receipt));
            }
        }
        Ok(None)
    }

    pub(crate) fn finish(
        mut self,
        terminal: NativeFinalitySource<'_>,
        visit: impl FnMut(&CertifiedBlock, &[u8]) -> Result<(), NativeJournalError>,
    ) -> Result<(CertifiedBlock, NativeJournalCursor), NativeJournalError> {
        let latest = self
            .visit_page(terminal, visit)?
            .ok_or("committee history has no certified successor")?;
        let prefix = self.prefix.ok_or("committee history has no genesis")?;
        let mut clock = NativeJournalCursor::new(
            self.chain.clone(),
            self.network,
            SumeragiRootScope::Global,
            self.limits,
            self.budget,
        )?;
        clock.base = Some(PhaseBase {
            height: self.height,
            max_height: self.max_height,
            prefix,
            archive: self.archive.cloned(),
        });
        clock.tip = Some(latest.committed().clone());
        Ok((latest, clock))
    }
}
