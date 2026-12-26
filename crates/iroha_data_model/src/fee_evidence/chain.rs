//! Bounded verification of one accounting period across consecutive finality windows.
//!
//! One window proof holds a limited number of blocks and bytes, while the collections,
//! conversion, settlement and claims behind one reward can span months. The verifier in this
//! module therefore reads an ordered chain of windows one at a time and keeps only what a
//! later block can still depend on. A single window is a chain of length one.
use super::{statement::FinalityChain, *};
use crate::{
    account::AccountId,
    sumeragi_finality::VerifiedSumeragiBlock,
    validation_fee::{
        ValidationFeePolicyRegistryV1, ValidationFeePolicySnapshotCommitmentV1,
        honiara_month_bounds, retail_fee_receipt_chain_hash_v1, retail_fee_receipt_id_v1,
    },
    validation_fee_rewards::{
        allocate, cumulative_reward, reference_minimum, validation_fee_reward_state_key,
    },
};
use iroha_primitives::bigint::BigInt;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

/// Maximum immutable record identities and wallet receipt cursors retained by one chain.
///
/// Refusing a receipt, claim or conversion that is repeated in a later window requires the
/// identity of every earlier one, so this is the only retained state that grows with the
/// period. Identities have a fixed size. A chain that exceeds the bound is refused; it is
/// never accepted with a weaker replay check.
pub const MAX_FEE_EVIDENCE_CHAIN_RECORDS_V1: usize = 1 << 26;

/// Verifier of consecutive accounting windows against one independent trust anchor.
///
/// The anchor pins the opening checkpoint of the first window and the closing block of the
/// last one. Neighbouring windows share their boundary block: the last block of one window is
/// the first block of the next. No later window supplies a trust root. It must open on the
/// exact block, execution result, committee and schedule that the previous window closed
/// with. That execution result commits the complete accounting corpus and policy registry,
/// so the boundary block carries the same authenticated accounting state in both windows.
///
/// Between windows the verifier retains the finality decisions needed for the next block, the
/// last registry, each wallet's receipt cursor, the unspent collections of every billing
/// month, the unfinished exposure cursor and its funding, each beneficiary's unclaimed credit
/// and the identities of immutable records. The caller can drop a window as soon as
/// [`Self::verify_window`] returns.
#[derive(Debug)]
pub struct FeeEvidenceChainVerifierV1 {
    network_id: crate::NetworkId,
    finality: FinalityChain,
    accounting: Option<Accounting>,
    refused: bool,
}
impl FeeEvidenceChainVerifierV1 {
    /// Begin at the independently authenticated opening checkpoint.
    ///
    /// # Errors
    /// Returns an error if the checkpoint is invalid or the pinned closing does not follow it.
    pub fn new(anchor: &FeeEvidenceTrustAnchorV1) -> Result<Self, String> {
        Ok(Self {
            network_id: anchor.network_id,
            finality: FinalityChain::new(anchor)?,
            accounting: None,
            refused: false,
        })
    }

    /// Height of the last authenticated block, where the next window must open.
    #[must_use]
    pub fn authenticated_height(&self) -> u64 {
        self.finality.height()
    }

    /// Whether every block up to the independently pinned closing block was verified.
    #[must_use]
    pub fn reached_closing(&self) -> bool {
        !self.refused && self.accounting.is_some() && self.finality.is_complete()
    }

    /// Verify the next window and account for every block after its opening block.
    ///
    /// `observe` receives each block after the chain's opening checkpoint exactly once, in
    /// order, after all checks of that block succeeded. A window's opening block is never
    /// observed: it is either the trusted checkpoint or a block of the previous window. What
    /// was observed is a conclusion about the chain only after [`Self::finish`] succeeds.
    ///
    /// # Errors
    /// Returns an error for an unsupported version, an incomplete or unbounded window, a gap,
    /// an overlap or another opening state than the previous closing, invalid finality,
    /// mismatched roots or policy provenance, altered or repeated immutable records, invalid
    /// reward evidence, accounting that does not conserve funds, a chain beyond
    /// [`MAX_FEE_EVIDENCE_CHAIN_RECORDS_V1`], or a refusal by `observe`. After an error the
    /// verifier accepts no further window.
    pub fn verify_window(
        &mut self,
        window: &FeeEvidenceWindowProofV1,
        mut observe: impl FnMut(
            &FeeEvidenceFinalizedBlockV1,
            &VerifiedSumeragiBlock,
        ) -> Result<(), String>,
    ) -> Result<(), String> {
        if std::mem::replace(&mut self.refused, true) {
            return Err("native fee evidence chain has already refused a window".into());
        }
        if window.version != 1 {
            return Err("unsupported native fee accounting window version".into());
        }
        self.finality.begin_window(&window.blocks)?;
        for (index, block) in window.blocks.iter().enumerate() {
            let decision = if index == 0 {
                self.finality.reopen(&block.finality)?
            } else {
                self.finality.extend(&block.finality)?
            };
            verify_block(
                block,
                decision.height(),
                decision.execution().ordinary_writes_root,
            )?;
            if index > 0 {
                self.accounting
                    .as_mut()
                    .ok_or("missing opening custody")?
                    .advance(block, &self.network_id)?;
                observe(block, &decision)?;
            } else if self.accounting.is_none() {
                self.accounting = Some(Accounting::open(block, &self.network_id)?);
            }
            // Otherwise the previous window has already accounted for this boundary block.
            // The checks above prove that it carries the same certified corpus here.
        }
        self.refused = false;
        Ok(())
    }

    /// Conclude the chain at its independently pinned closing block.
    ///
    /// # Errors
    /// Returns an error if a window was refused, if the chain is empty or ends before the
    /// pinned closing block, or if the opening reserve cannot back its unfinished pages.
    pub fn finish(self) -> Result<(), String> {
        if self.refused {
            return Err("native fee evidence chain has already refused a window".into());
        }
        if !self.finality.is_complete() {
            return Err(format!(
                "native fee evidence ends at block {} before its independently pinned closing",
                self.finality.height()
            ));
        }
        self.accounting
            .ok_or("missing opening custody")?
            .conservation
            .finish()
    }
}

/// Accounting that a later block can still depend on, independent of window boundaries.
#[derive(Debug)]
struct Accounting {
    immutable: ImmutableRecords,
    receipts: ReceiptHistory,
    conservation: Conservation,
    height: u64,
    registry: Option<ValidationFeePolicyRegistryV1>,
}
impl Accounting {
    /// Begin with the post-block state of the trusted opening checkpoint.
    fn open(
        block: &FeeEvidenceFinalizedBlockV1,
        network: &crate::NetworkId,
    ) -> Result<Self, String> {
        let records = &block.evidence.records;
        let mut immutable = ImmutableRecords::default();
        immutable.retain_all(records)?;
        verify_registry_transition(block, network, None)?;
        let mut receipts = ReceiptHistory::default();
        receipts.advance(records)?;
        let conservation = Conservation::open(records)?;
        Ok(Self {
            immutable,
            receipts,
            conservation,
            height: block.finality.height(),
            registry: block.registry.clone(),
        })
    }

    /// Account for the certified successor of the last block.
    fn advance(
        &mut self,
        block: &FeeEvidenceFinalizedBlockV1,
        network: &crate::NetworkId,
    ) -> Result<(), String> {
        let records = &block.evidence.records;
        self.immutable.retain_all(records)?;
        verify_registry_transition(block, network, Some((self.height, self.registry.as_ref())))?;
        self.receipts.advance(records)?;
        self.conservation.advance(records)?;
        require_bounded_history(
            self.immutable.len().saturating_add(self.receipts.len()),
            MAX_FEE_EVIDENCE_CHAIN_RECORDS_V1,
        )?;
        self.height = block.finality.height();
        if self.registry != block.registry {
            self.registry.clone_from(&block.registry);
        }
        Ok(())
    }
}

/// Refuse a chain whose retained identities exceed their bound.
fn require_bounded_history(retained: usize, maximum: usize) -> Result<(), String> {
    if retained > maximum {
        return Err(format!(
            "native fee evidence chain retains {retained} immutable records above {maximum}"
        ));
    }
    Ok(())
}

/// Authenticate one block's complete corpus and check every rule that needs no other block.
fn verify_block(
    block: &FeeEvidenceFinalizedBlockV1,
    height: u64,
    root: Hash,
) -> Result<(), String> {
    let at_ms = u64::try_from(block.header().creation_time().as_millis())
        .map_err(|_| "block time overflow")?;
    if !block.evidence.verify(root)
        || block
            .evidence
            .snapshot_witness
            .commitment()?
            .evaluated_height
            != height
        || !block.policy_witness.verify(root)
        || block.policy_witness.commitment()?
            != ValidationFeePolicySnapshotCommitmentV1::from_registry(
                height,
                at_ms,
                block.registry.as_ref(),
            )
    {
        return Err("native fee receipt or Parliament registry proof mismatch".into());
    }
    if block.registry.as_ref() != block.evidence.registry() {
        return Err("native fee registry preimage differs from retained corpus".into());
    }
    if let Some(registry) = &block.registry {
        registry.validate().map_err(|e| e.to_string())?;
    }
    let records = &block.evidence.records;
    let effective = block
        .registry
        .as_ref()
        .and_then(|registry| registry.payout_policies.effective_entry_at_height(height));
    let retained = effective.or_else(|| {
        block
            .registry
            .as_ref()
            .and_then(|registry| registry.payout_policies.head())
    });
    let custody = records
        .iter()
        .filter_map(|r| match &r.payload {
            FeeEvidencePayloadV1::RewardCustody(c) => Some(c),
            _ => None,
        })
        .collect::<Vec<_>>();
    match retained {
        None if records.iter().any(|record| {
            !matches!(
                record.payload,
                FeeEvidencePayloadV1::PolicyRegistry(_)
                    | FeeEvidencePayloadV1::RetailReceipt(_)
                    | FeeEvidencePayloadV1::RetailReceiptHead(_)
            )
        }) =>
        {
            return Err("unconfigured fees have native reward records".into());
        }
        Some(entry) if custody.len() != 1 || entry.payout_binding != custody[0].binding => {
            return Err(
                "reward custody binding differs from the independently finalized Parliament conversion policy".into(),
            );
        }
        _ => (),
    }
    if let Some(c) = custody.first() {
        if effective.is_none()
            && records.iter().any(|record| {
                matches!(
                    record.payload,
                    FeeEvidencePayloadV1::RewardAttempt(_)
                        | FeeEvidencePayloadV1::RewardAllocation(_)
                        | FeeEvidencePayloadV1::RewardEntitlement(_)
                        | FeeEvidencePayloadV1::RewardClaim(_)
                )
            })
        {
            return Err("inactive payout lifecycle contains a monetary reward effect".into());
        }
        verify_reward_records(records, c, height, at_ms)?;
    }
    for record in records {
        if let FeeEvidencePayloadV1::RetailReceipt(receipt) = &record.payload
            && !block.registry.as_ref().is_some_and(|registry| {
                registry.registered_policies.iter().any(|entry| {
                    entry.policy_hash == receipt.policy_hash
                        && entry.policy.policy_version == receipt.policy_revision
                })
            })
        {
            return Err("native fee receipt policy provenance is absent".into());
        }
    }
    Ok(())
}

/// Check one block's conversion, allocation, entitlement and claim records under its custody.
fn verify_reward_records(
    records: &[FeeEvidenceRecordV1],
    c: &FeeRewardCustodySnapshotV1,
    height: u64,
    at_ms: u64,
) -> Result<(), String> {
    verify_beneficiary_sources(records, &c.binding)?;
    verify_entitlement_sources(records, &c.binding)?;
    let mut attempt = None;
    for record in records {
        let leaf = match &record.payload {
            FeeEvidencePayloadV1::RewardAttempt(a) => {
                if attempt.replace(a).is_some() {
                    return Err("multiple native conversion attempts in one block".into());
                }
                format!("Attempt/{}", a.attempted_at_height)
            }
            FeeEvidencePayloadV1::RewardClaim(claim) => {
                if claim.claimed_at_ms != at_ms {
                    return Err("funded claim time differs from its certified block".into());
                }
                format!("Claim/{}", claim.sequence)
            }
            FeeEvidencePayloadV1::RewardService(service) => {
                format!("Service/{:020}", service.earning_period_start_ms)
            }
            _ => continue,
        };
        if validation_fee_reward_state_key(&c.binding, &leaf)? != record.key {
            return Err("native reward key differs from its custody or identity".into());
        }
    }
    if let Some(attempt) = attempt {
        if attempt.lifecycle_seal != c.binding.lifecycle_seal().map_err(|e| e.to_string())?
            || attempt.attempted_at_ms != at_ms
            || attempt.sbd_minor > c.binding.max_sbd_per_attempt_minor
        {
            return Err("native conversion attempt differs from governed limits".into());
        }
        for observation in &attempt.reference_observations {
            verify_reference_observation(observation)?;
        }
        if reference_minimum(
            &c.binding,
            &attempt.reference_observations,
            at_ms,
            height,
            attempt.sbd_minor,
            c.xor_scale,
        )? != Some(attempt.min_xor_minor)
        {
            return Err("native reference quorum, freshness or exact minimum differs".into());
        }
    }
    for allocation in records.iter().filter_map(|r| match &r.payload {
        FeeEvidencePayloadV1::RewardAllocation(a) => Some(a),
        _ => None,
    }) {
        let attempt = attempt.ok_or("allocation has no unique native conversion attempt")?;
        if allocation.lifecycle_seal != attempt.lifecycle_seal
            || allocation.sbd_minor != attempt.sbd_minor
            || allocation.min_xor_minor != attempt.min_xor_minor
            || allocation.earning_period_start_ms != attempt.earning_period_start_ms
            || allocation.converted_at_ms != at_ms
            || allocation.reference_observations != attempt.reference_observations
            || allocate(allocation.xor_minor, &allocation.service_blocks)?
                != allocation.gross_shares
            || !records.iter().any(|source| {
                let FeeEvidencePayloadV1::RewardService(service) = &source.payload else {
                    return false;
                };
                service.earning_period_start_ms == allocation.earning_period_start_ms
                    && service.service_blocks == allocation.service_blocks
            })
        {
            return Err(
                "allocation differs from funded conversion or authenticated historical service"
                    .into(),
            );
        }
    }
    Ok(())
}

/// Each snapshot was individually authenticated above. Check the transitions
/// as well, so an unrelated but internally valid registry cannot replace a
/// funding policy between collection and conversion.
///
/// `parent` is the previous block's height and registry, absent only for the trusted opening.
fn verify_registry_transition(
    block: &FeeEvidenceFinalizedBlockV1,
    network: &crate::NetworkId,
    parent: Option<(u64, Option<&ValidationFeePolicyRegistryV1>)>,
) -> Result<(), String> {
    let previous = parent.and_then(|(_, registry)| registry);
    let Some(registry) = &block.registry else {
        if previous.is_some() {
            return Err("native fee registry disappeared from the accounting window".into());
        }
        return Ok(());
    };
    let height = block.finality.height();
    if registry
        .head()
        .is_some_and(|entry| entry.policy.network_id != *network)
    {
        return Err("pricing policy belongs to another network".into());
    }
    let pricing_height = |entry: &crate::validation_fee::ValidationFeePolicyRegistryEntryV1| {
        entry.parliament_authorization.enacted_at_height
    };
    let payout_height = |entry: &crate::validation_fee::ValidationFeePayoutPolicyEntryV1| {
        entry.parliament_authorization.enacted_at_height
    };
    if registry
        .head()
        .is_some_and(|entry| pricing_height(entry) > height)
        || registry
            .payout_policies
            .head()
            .is_some_and(|entry| payout_height(entry) > height)
        || registry
            .history
            .as_ref()
            .is_some_and(|history| history.archived_at_height >= height)
    {
        return Err("native fee registry refers to a future enactment or archive".into());
    }
    // The trusted opening may already contain enacted or compacted policy.
    let Some((parent, _)) = parent else {
        return Ok(());
    };
    if let Some(previous) = previous {
        if previous.history != registry.history {
            // Wallets can hold the pricing frontier back. Check that the
            // retained price is possible by this block, without assuming
            // every wallet is current. Core always uses parent service
            // height and skips compaction in a block with a new enactment.
            let frontier = registry.registered_policies.first().map_or(0, |first| {
                first
                    .policy
                    .effective_from_ms
                    .min(block.header().creation_time_ms)
            });
            let compacted = previous
                .compacted_suffix(parent, frontier, parent)
                .map_err(|e| format!("invalid native fee compaction: {e}"))?;
            if compacted.as_ref() != Some(registry) {
                return Err("native fee compaction differs from its parent".into());
            }
        } else if !registry
            .registered_policies
            .starts_with(&previous.registered_policies)
            || !registry
                .payout_policies
                .entries
                .starts_with(&previous.payout_policies.entries)
        {
            return Err("native fee registry rewrote an enacted revision".into());
        }
    } else if registry.history.is_some() {
        return Err("native fee compaction has no original parent registry".into());
    }
    let last_price = previous
        .and_then(|p| p.head())
        .map_or(0, |p| p.policy.policy_version);
    let last_payout = previous
        .and_then(|p| p.payout_policies.head())
        .map_or(0, |p| p.revision);
    if registry
        .payout_policies
        .entries
        .iter()
        .any(|p| p.revision > last_payout && payout_height(p) != height)
    {
        return Err("payout enactment differs from its first certified block".into());
    }
    for entry in registry
        .registered_policies
        .iter()
        .filter(|p| p.policy.policy_version > last_price)
    {
        let now = block.header().creation_time_ms;
        if pricing_height(entry) != height || entry.policy.notice_published_at_ms > now {
            return Err(
                "pricing enactment or notice differs from its first certified block".into(),
            );
        }
        crate::validation_fee::validate_retail_activation(now, entry.policy.effective_from_ms)?;
    }
    Ok(())
}

/// Identities of records that can never be repeated or changed later in the chain.
#[derive(Debug, Default)]
pub(super) struct ImmutableRecords {
    /// Receipts, conversion attempts, entitlements and claims, which occur exactly once.
    once: BTreeSet<Hash>,
    /// Payload of each source that later blocks can attach again, and whether an
    /// allocation has already been funded rather than only attached.
    sources: BTreeMap<Hash, (Hash, bool)>,
}
impl ImmutableRecords {
    fn len(&self) -> usize {
        self.once.len().saturating_add(self.sources.len())
    }

    fn retain_all(&mut self, records: &[FeeEvidenceRecordV1]) -> Result<(), String> {
        records.iter().try_for_each(|record| self.retain(record))
    }

    /// Retain one record's identity, or refuse a repeated or changed immutable record.
    pub(super) fn retain(&mut self, record: &FeeEvidenceRecordV1) -> Result<(), String> {
        let refusal =
            || String::from("native immutable fee record is replayed or changed across blocks");
        let key = Hash::new(record.key.as_ref().as_bytes());
        let (payload, repeatable, funded) = match &record.payload {
            FeeEvidencePayloadV1::RewardCustody(_)
            | FeeEvidencePayloadV1::PolicyRegistry(_)
            | FeeEvidencePayloadV1::RewardService(_)
            | FeeEvidencePayloadV1::RetailReceiptHead(_) => return Ok(()),
            FeeEvidencePayloadV1::RetailReceipt(_)
            | FeeEvidencePayloadV1::RewardAttempt(_)
            | FeeEvidencePayloadV1::RewardEntitlement(_)
            | FeeEvidencePayloadV1::RewardClaim(_) => {
                return if self.sources.contains_key(&key) || !self.once.insert(key) {
                    Err(refusal())
                } else {
                    Ok(())
                };
            }
            // Original allocation and source copies commit the same underlying receipt.
            FeeEvidencePayloadV1::RewardAllocation(allocation) => {
                (norito::to_bytes(allocation), false, true)
            }
            FeeEvidencePayloadV1::RewardAllocationSource(allocation) => {
                (norito::to_bytes(allocation), true, false)
            }
            FeeEvidencePayloadV1::RewardExposure(_)
            | FeeEvidencePayloadV1::RewardBeneficiaryAlias(_)
            | FeeEvidencePayloadV1::RewardBeneficiaryRevision(_) => {
                (norito::to_bytes(&record.payload), true, false)
            }
        };
        let payload = Hash::new(payload.map_err(|error| error.to_string())?);
        if self.once.contains(&key) {
            return Err(refusal());
        }
        match self.sources.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert((payload, funded));
            }
            Entry::Occupied(mut entry) => {
                let (previous, seen_funded) = entry.get_mut();
                if *previous != payload || !(repeatable || (funded && !*seen_funded)) {
                    return Err(refusal());
                }
                *seen_funded |= funded;
            }
        }
        Ok(())
    }
}

/// Last authenticated receipt position of each wallet seen in the chain.
///
/// A wallet can be recovered under a new account. Its original wallet ID and
/// receipt sequence still identify one chain. Each block retains the final head,
/// even when multiple receipts arrived in a different state-key order.
#[derive(Debug, Default)]
pub(super) struct ReceiptHistory(BTreeMap<[u8; 32], (u64, Option<[u8; 32]>)>);
impl ReceiptHistory {
    fn len(&self) -> usize {
        self.0.len()
    }

    /// Extend every changed wallet's history by one block.
    pub(super) fn advance(&mut self, records: &[FeeEvidenceRecordV1]) -> Result<(), String> {
        let mut receipts: Vec<_> = records
            .iter()
            .filter_map(|record| match &record.payload {
                FeeEvidencePayloadV1::RetailReceipt(receipt) => Some(receipt),
                _ => None,
            })
            .collect();
        receipts.sort_unstable_by_key(|r| r.sequence);
        let mut changed = BTreeSet::new();
        for r in receipts {
            if r.receipt_id
                != retail_fee_receipt_id_v1(
                    &r.account_id,
                    r.kind,
                    r.billing_month_start_ms,
                    r.source_transaction_hash,
                    r.effective_at_ms,
                )?
            {
                return Err("native fee receipt ID differs from its billing context".into());
            }
            let wallet = retail_fee_head_path_v1(&r.wallet_id)?;
            // The first visible predecessor may predate the opening checkpoint.
            let prior = r
                .sequence
                .checked_sub(1)
                .ok_or("zero native receipt sequence")?;
            if (prior == 0) != r.previous_receipt_hash.is_none()
                || self
                    .0
                    .get(&wallet)
                    .is_some_and(|cursor| *cursor != (prior, r.previous_receipt_hash))
            {
                return Err("native receipt breaks the wallet's previous hash or sequence".into());
            }
            self.0.insert(
                wallet,
                (r.sequence, Some(retail_fee_receipt_chain_hash_v1(r)?)),
            );
            changed.insert(wallet);
        }
        for record in records {
            if let FeeEvidencePayloadV1::RetailReceiptHead(head) = &record.payload {
                let wallet = retail_fee_head_path_v1(&head.wallet_id)?;
                let cursor = (head.sequence, head.last_receipt_hash);
                if self
                    .0
                    .insert(wallet, cursor)
                    .is_some_and(|prior| prior != cursor)
                {
                    return Err("native fee receipt head differs from its wallet history".into());
                }
                changed.remove(&wallet);
            }
        }
        if !changed.is_empty() {
            return Err("native fee receipt has no closing wallet head".into());
        }
        Ok(())
    }
}

/// Position inside the newest funded allocation.
///
/// Core credits one archive page before transactions. It follows predecessor
/// links within a validator, then starts the next validator at its newest page.
/// A conversion at the end of the block can only start a new cursor.
#[derive(Debug)]
pub(super) enum ExposureCursor {
    /// No page or conversion is visible yet; the checkpoint may be midway through one.
    Unobserved,
    /// The only page that the next block can credit.
    Next {
        /// Funded allocation whose pages remain.
        allocation: Box<ValidationFeeRewardAllocation>,
        /// Validator whose pages come next.
        validator: AccountId,
        /// Exact page index, absent before the validator's newest page is visible.
        page: Option<u64>,
        /// End of the service range that the page must cover.
        service_end: u64,
    },
    /// Every page of the newest allocation is credited.
    Complete,
}

impl ExposureCursor {
    // Uncredited pages are still reserved. Earlier validators have finished,
    // the current one retains its chronological prefix and later ones have
    // their full gross awards outstanding.
    pub(super) fn uncredited(&self) -> Result<u128, String> {
        use std::ops::Bound::{Excluded, Unbounded};
        let Self::Next {
            allocation,
            validator,
            service_end,
            ..
        } = self
        else {
            return Ok(0);
        };
        let gross = allocation
            .gross_shares
            .get(validator)
            .ok_or("missing gross award")?;
        let total = allocation
            .service_blocks
            .get(validator)
            .ok_or("missing validator service")?;
        let prefix = cumulative_reward(*gross, *service_end, *total)?;
        allocation
            .gross_shares
            .range((Excluded(validator), Unbounded))
            .try_fold(prefix, |sum, (_, amount)| sum.checked_add(*amount))
            .ok_or_else(|| "outstanding reward allocation overflow".into())
    }

    pub(super) fn advance<'records>(
        &mut self,
        records: &'records [FeeEvidenceRecordV1],
        next_allocation: u64,
    ) -> Result<Option<&'records ValidationFeeRewardEntitlement>, String> {
        let mut funding = None;
        let mut entitlement = None;
        for record in records {
            match &record.payload {
                FeeEvidencePayloadV1::RewardAllocation(a) if funding.replace(a).is_some() => {
                    return Err("multiple funded conversions in one block".into());
                }
                FeeEvidencePayloadV1::RewardEntitlement(e) if entitlement.replace(e).is_some() => {
                    return Err("multiple automatic reward pages in one block".into());
                }
                _ => (),
            }
        }
        if entitlement.is_none() && matches!(self, Self::Next { .. }) {
            return Err("missing automatic reward page for an unfinished allocation".into());
        }
        if let Some(e) = entitlement {
            let before_conversion = funding.map_or(next_allocation, |a| a.sequence);
            // A trusted checkpoint may begin midway through a conversion. Its
            // first visible receipt establishes the remaining predecessor chain.
            let contiguous = match self {
                Self::Unobserved => true,
                Self::Next {
                    validator,
                    page,
                    service_end,
                    ..
                } => {
                    *validator == e.validator
                        && page.is_none_or(|index| index == e.page_index)
                        && *service_end == e.service_end
                }
                Self::Complete => false,
            };
            if !contiguous
                || e.allocation_sequence.checked_add(1) != Some(before_conversion)
                || e.service_start < e.page_index
                || (e.page_index == 0 && e.service_start != 0)
            {
                return Err(
                    "automatic reward entitlement has a replay or exposure page gap".into(),
                );
            }
            let source = records
                .iter()
                .find_map(|r| match &r.payload {
                    FeeEvidencePayloadV1::RewardAllocationSource(a)
                        if a.sequence == e.allocation_sequence =>
                    {
                        Some(a)
                    }
                    _ => None,
                })
                .ok_or("automatic reward entitlement has no funded allocation source")?;
            self.follow(source, e);
        }
        if let Some(a) = funding {
            if matches!(self, Self::Next { .. })
                || a.sequence.checked_add(1) != Some(next_allocation)
            {
                return Err("conversion overlaps an unfinished automatic allocation".into());
            }
            let (validator, &service_end) = a
                .service_blocks
                .first_key_value()
                .ok_or("funded conversion lacks validator service")?;
            *self = Self::Next {
                allocation: Box::new(a.clone()),
                validator: validator.clone(),
                page: None,
                service_end,
            };
        }
        Ok(entitlement)
    }

    /// Move from a credited page to the only page that can follow it.
    fn follow(
        &mut self,
        source: &ValidationFeeRewardAllocation,
        credited: &ValidationFeeRewardEntitlement,
    ) {
        use std::ops::Bound::{Excluded, Unbounded};
        // Every page attaches the same source, so copy it only when it is new here.
        let allocation = match std::mem::replace(self, Self::Complete) {
            Self::Next { allocation, .. } if *allocation == *source => allocation,
            _ => Box::new(source.clone()),
        };
        let next = if let Some(previous) = credited.page_index.checked_sub(1) {
            Some((
                credited.validator.clone(),
                Some(previous),
                credited.service_start,
            ))
        } else {
            allocation
                .service_blocks
                .range((Excluded(&credited.validator), Unbounded))
                .next()
                .map(|(validator, &service_end)| (validator.clone(), None, service_end))
        };
        if let Some((validator, page, service_end)) = next {
            *self = Self::Next {
                allocation,
                validator,
                page,
                service_end,
            };
        }
    }
}

#[derive(Debug, Default)]
struct BeneficiaryCredit {
    known: u128,
    drained: bool,
}

/// Unclaimed credit of each original beneficiary seen in the chain.
#[derive(Debug, Default)]
struct BeneficiaryCredits(BTreeMap<AccountId, BeneficiaryCredit>);

impl BeneficiaryCredits {
    fn accrue(&mut self, page: &ValidationFeeRewardEntitlement) -> Result<u128, String> {
        let mut total = 0u128;
        for (historical, &amount) in &page.shares {
            let beneficiary = page
                .beneficiaries
                .get(historical)
                .ok_or("automatic reward entitlement lacks a beneficiary")?;
            let credit = self.0.entry(beneficiary.clone()).or_default();
            credit.known = credit
                .known
                .checked_add(amount)
                .ok_or("automatic entitlement balance overflow")?;
            total = total
                .checked_add(amount)
                .ok_or("automatic entitlement page overflow")?;
        }
        Ok(total)
    }

    // Return only the amount that must come from before this chain. A claim
    // drains all credit for the original beneficiary, including after recovery.
    fn drain(&mut self, claim: &ValidationFeeRewardClaim) -> Result<u128, String> {
        let credit = self.0.entry(claim.beneficiary_id.clone()).or_default();
        let excess = claim
            .xor_minor
            .checked_sub(credit.known)
            .ok_or("claim leaves unpaid credit for its beneficiary")?;
        if credit.drained && excess != 0 {
            return Err("claim exceeds automatic entitlement after an earlier full claim".into());
        }
        credit.known = 0;
        credit.drained = true;
        Ok(excess)
    }
}

/// Running conservation of collections, conversions, entitlements and claims.
#[derive(Debug)]
pub(super) struct Conservation {
    expected: ValidationFeeRewardsState,
    // The opening snapshot commits only the aggregate pending balance. Later
    // collections retain their original billing month, even on late settlement.
    opening_sbd: u128,
    collected_by_month: BTreeMap<u64, u64>,
    cursor: ExposureCursor,
    opening_allocation_sequence: u64,
    credits: BeneficiaryCredits,
    opening_unattributed: u128,
}
impl Conservation {
    /// Begin with the post-block custody of the trusted opening checkpoint.
    pub(super) fn open(opening: &[FeeEvidenceRecordV1]) -> Result<Self, String> {
        let expected = custody_state(opening);
        let mut cursor = ExposureCursor::Unobserved;
        // The checkpoint is post-block. Reserve any visible unpaid opening page
        // for its true beneficiaries, without debiting opening claims a second time.
        let mut credits = BeneficiaryCredits::default();
        if let Some(page) = cursor.advance(opening, expected.next_allocation)? {
            credits.accrue(page)?;
        }
        for record in opening {
            if let FeeEvidencePayloadV1::RewardClaim(claim) = &record.payload {
                credits.drain(claim)?;
            }
        }
        let opening_unattributed = credits
            .0
            .values()
            .try_fold(expected.reserved_xor, |sum, credit| {
                sum.checked_sub(credit.known)
            })
            .ok_or("opening entitlement exceeds trusted opening reward reserve")?;
        Ok(Self {
            opening_sbd: expected.pending_sbd_total,
            opening_allocation_sequence: expected.next_allocation,
            expected,
            collected_by_month: BTreeMap::new(),
            cursor,
            credits,
            opening_unattributed,
        })
    }

    /// Account for the next block and compare the result with its certified custody.
    pub(super) fn advance(&mut self, records: &[FeeEvidenceRecordV1]) -> Result<(), String> {
        // Records are grouped by type below, while native claims precede the
        // scheduled conversion. A valid claim-and-refill block can therefore
        // have a temporary audit sum above u128 even though every live reserve
        // remains within u128. Narrow only the final conserved block balance.
        let mut reserved_xor = BigInt::from(self.expected.reserved_xor);
        let custody = records.iter().find_map(|r| match &r.payload {
            FeeEvidencePayloadV1::RewardCustody(c) => Some(c),
            _ => None,
        });
        let mut allocations = BTreeMap::new();
        let mut claims = BTreeMap::new();
        if let Some(custody) = custody {
            verify_entitlement_sources(records, &custody.binding)?;
        }
        for record in records {
            match &record.payload {
                FeeEvidencePayloadV1::RetailReceipt(r) => {
                    if r.collected_minor > 0 {
                        let month = r.billing_month_start_ms;
                        if honiara_month_bounds(month)?.0 != month {
                            return Err("SBD collection has a noncanonical billing month".into());
                        }
                        let credit = self.collected_by_month.entry(month).or_default();
                        *credit = credit
                            .checked_add(r.collected_minor)
                            .ok_or("monthly SBD receipt credit overflow")?;
                        self.expected.pending_sbd_total = self
                            .expected
                            .pending_sbd_total
                            .checked_add(u128::from(r.collected_minor))
                            .ok_or("SBD receipt credit overflow")?;
                    }
                }
                FeeEvidencePayloadV1::RewardAttempt(a) => {
                    let binding = &custody
                        .ok_or("conversion attempt has no native custody")?
                        .binding;
                    if self.expected.last_attempt_ms.is_some_and(|last| {
                        a.attempted_at_ms
                            .checked_sub(last)
                            .is_none_or(|delta| delta < binding.min_interval_ms)
                    }) || self.expected.last_attempt_height >= a.attempted_at_height
                        || a.earning_period_start_ms >= honiara_month_bounds(a.attempted_at_ms)?.0
                    {
                        return Err(
                            "conversion attempt replays a rate window or immature earning period"
                                .into(),
                        );
                    }
                    self.expected.last_attempt_ms = Some(a.attempted_at_ms);
                    self.expected.last_attempt_height = a.attempted_at_height;
                }
                FeeEvidencePayloadV1::RewardAllocation(a) => {
                    if allocations.insert(a.sequence, a).is_some() {
                        return Err("duplicate allocation sequence".into());
                    }
                }
                FeeEvidencePayloadV1::RewardClaim(c) if claims.insert(c.sequence, c).is_some() => {
                    return Err("duplicate claim sequence".into());
                }
                _ => (),
            }
        }
        for (sequence, a) in allocations {
            if sequence != self.expected.next_allocation {
                return Err("allocation sequence has a gap or replay".into());
            }
            self.expected.next_allocation = sequence
                .checked_add(1)
                .ok_or("allocation sequence overflow")?;
            let binding = &custody.ok_or("allocation has no native custody")?.binding;
            let day = a
                .converted_at_ms
                .checked_add(39_600_000)
                .ok_or("Honiara conversion day overflow")?
                / 86_400_000;
            if self.expected.conversion_day != day {
                self.expected.conversion_day = day;
                self.expected.converted_today_sbd = 0;
            }
            self.expected.converted_today_sbd = self
                .expected
                .converted_today_sbd
                .checked_add(a.sbd_minor)
                .ok_or("daily conversion sum overflow")?;
            if self.expected.converted_today_sbd > binding.max_sbd_per_day_minor {
                return Err("conversion exceeds governed daily cap".into());
            }
            self.expected.last_conversion_ms = Some(a.converted_at_ms);

            self.expected.pending_sbd_total = self
                .expected
                .pending_sbd_total
                .checked_sub(u128::from(a.sbd_minor))
                .ok_or("conversion exceeds authenticated SBD credits")?;
            // All receipts in this block precede conversion, regardless of
            // key order. Spend the known month first so only the unavoidable
            // shortfall consumes the one shared opening balance.
            let credit = self
                .collected_by_month
                .entry(a.earning_period_start_ms)
                .or_default();
            let from_month = a.sbd_minor.min(*credit);
            *credit -= from_month;
            self.opening_sbd = self
                .opening_sbd
                .checked_sub(u128::from(a.sbd_minor - from_month))
                .ok_or("conversion exceeds its earning month's collections and opening SBD")?;
            reserved_xor = reserved_xor
                .checked_add(&BigInt::from(a.xor_minor))
                .map_err(|error| format!("XOR allocation audit overflow: {error}"))?;
        }
        if let Some(entitlement) = self
            .cursor
            .advance(records, self.expected.next_allocation)?
        {
            let accrued = self.credits.accrue(entitlement)?;
            if entitlement.allocation_sequence < self.opening_allocation_sequence {
                self.opening_unattributed = self
                    .opening_unattributed
                    .checked_sub(accrued)
                    .ok_or("old entitlement exceeds trusted opening reward reserve")?;
            }
        }
        for (sequence, c) in claims {
            if sequence != self.expected.next_claim {
                return Err("claim sequence has a gap or replay".into());
            }
            self.expected.next_claim = sequence.checked_add(1).ok_or("claim sequence overflow")?;
            let binding = &custody.ok_or("claim has no native custody")?.binding;
            if c.lifecycle_seal != binding.lifecycle_seal().map_err(|e| e.to_string())?
                || c.xor_minor < u128::from(binding.min_reward_claim_xor_minor)
            {
                return Err("claim violates governed lifecycle or retained-dust threshold".into());
            }
            let from_opening = self.credits.drain(c)?;
            self.opening_unattributed = self
                .opening_unattributed
                .checked_sub(from_opening)
                .ok_or("claim exceeds automatic entitlement and trusted opening reward balance")?;
            reserved_xor = reserved_xor
                .checked_sub(&BigInt::from(c.xor_minor))
                .map_err(|error| format!("XOR claim audit overflow: {error}"))?;
            if reserved_xor.is_negative() {
                return Err("claim exceeds reserved XOR".into());
            }
        }
        self.expected.reserved_xor = reserved_xor
            .try_to_u128()
            .ok_or("closing XOR reserve exceeds its balance bound")?;
        let actual = custody_state(records);
        if self.expected.pending_sbd_total != actual.pending_sbd_total
            || self.expected.reserved_xor != actual.reserved_xor
            || self.expected.next_allocation != actual.next_allocation
            || self.expected.next_claim != actual.next_claim
            || self.expected.last_attempt_ms != actual.last_attempt_ms
            || self.expected.last_attempt_height != actual.last_attempt_height
            || self.expected.last_conversion_ms != actual.last_conversion_ms
            || self.expected.conversion_day != actual.conversion_day
            || self.expected.converted_today_sbd != actual.converted_today_sbd
        {
            return Err(
                "native fee complete-window conservation differs from closing custody".into(),
            );
        }
        Ok(())
    }

    /// Conclude the chain at its closing custody.
    pub(super) fn finish(&self) -> Result<(), String> {
        // Until a new conversion occurs the opening reserve must still back
        // every unfinished page of the old allocation. New funding cannot
        // overlap a pending cursor, so it never enters the unattributed pool.
        if self.expected.next_allocation == self.opening_allocation_sequence
            && self.cursor.uncredited()? > self.opening_unattributed
        {
            return Err("uncredited reward pages exceed the remaining opening reserve".into());
        }
        Ok(())
    }
}

/// Post-block custody state, or the empty state before fees are configured.
fn custody_state(records: &[FeeEvidenceRecordV1]) -> ValidationFeeRewardsState {
    records
        .iter()
        .find_map(|r| match &r.payload {
            FeeEvidencePayloadV1::RewardCustody(c) => Some(c.state),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_history_is_refused_only_above_its_bound() {
        require_bounded_history(0, 2).unwrap();
        require_bounded_history(2, 2).unwrap();
        assert_eq!(
            require_bounded_history(3, 2).unwrap_err(),
            "native fee evidence chain retains 3 immutable records above 2"
        );
    }
}
