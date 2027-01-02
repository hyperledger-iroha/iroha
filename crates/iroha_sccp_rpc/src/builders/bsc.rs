//! BSC evidence builders (spec §4.13.3, §4.13.5, §7.2, §7.3).
//!
//! Skipping advances (every set-transition checkpoint after the newest stored set, then a step
//! from the latest finalized epoch checkpoint, which re-announces the newest set and refreshes
//! its freshness), bootstraps and receipt proofs, built from standard BSC JSON-RPC
//! ([`BscBuilder`]): `eth_getBlockByNumber` (BSC resolves the `finalized` tag by fast finality),
//! `eth_getTransactionReceipt` and `eth_getBlockReceipts`. Vote attestations are read from the
//! `extraData` of descendant headers. Everything built is untrusted until `iroha_sccp` verifies
//! it; the builders check header hashes, parent links and receipt roots locally, so a lying
//! endpoint is caught before submission.
//!
//! **Evidence.** The event block `B` is proven from the first anchor that works:
//!
//! 1. a vote attestation finalizing `B` or a descendant within 256 headers, under the stored set
//!    covering its target, when that set is still fresh [`super::FRESHNESS_MARGIN_MS`] from now
//!    (a superseded set until `ws_bound_ms` after its successor's checkpoint time, the newest
//!    set until `ws_bound_ms` after the newest finalized epoch checkpoint that re-announces it,
//!    `head.latest_finalized`);
//! 2. the nearest retained checkpoint `C ≥ B` with the headers `B ..= C` (`C − B ≤ 255`), for
//!    example an epoch checkpoint an advance recorded;
//! 3. otherwise `Backfill` segments of `max_backfill_headers` (256) headers from `C` down to
//!    within 255 blocks of `B`, then the headers up to the last backfilled checkpoint.

use std::ops::RangeInclusive;

use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::{
        inbound::SccpSourceProofBytesV1,
        light_client::{
            SccpLcAdvanceBytesV1, SccpLcBootstrapV1, SccpLcCheckpointV1, SccpLcConsensusSetV1,
            SccpLcHeadV1, SccpLightClientV1,
        },
    },
};
use iroha_sccp::{
    light_client::{
        bsc::{
            BscAdvanceStepV1, BscFinalityV1, BscHeaderSegmentV1, BscLcAdvanceV1, BscLcBootstrapV1,
            BscProofAnchorV1, BscSourceProofV1, BscStoredCheckpointRefV1, BscValidatorV1,
            BscVoteV1, activation_offset, header_announced_set, header_attestation, header_summary,
        },
        ethereum::EthereumEventSelectorV1,
        profile::{BSC_MAX_SEGMENT_HEADERS, BscChainProfileV1},
        proof::{SccpLcAdvanceV1, SccpLcBootstrapDataV1, SccpLcSegmentV1, SccpSourceProofV1},
    },
    v1::hashes::keccak256,
};

use super::{
    AdvanceBudgetV1, BuildError, Failures, SourceChainBuilder, SourceEventRefV1, SourceEvidenceV1,
    TairaLightClientView, backfill_bytes,
    ethereum::{EthereumEventV1, EvmEventBlockV1, evm_event_block, evm_headers_at},
    fit_advance, fresh_with_margin, plan_backfill,
};
use crate::{EvmClient, SourceSelection, evm::BlockTag};

/// Headers read at a time while looking for a finalizing vote attestation, and how far behind
/// the last block a proof may finalize its attestation is still looked for. A header usually
/// carries the attestation that finalizes the block two before it.
pub const ATTESTATION_SCAN: u64 = 32;
/// Epoch checkpoints beyond the light client's head that one advance looks at. The head's signing
/// set goes stale after `ws_bound_ms`, five days, which is under 1 000 epochs of 1 000 blocks
/// every 0.45 s, so this only ends the walk of an endpoint that reports finality far ahead.
const MAX_CHECKPOINT_WALK: u64 = 4_096;

/// The stored set covering vote target `target` and its successor, from the light client's
/// stored sets (any order): the set with the highest first covered height at or below `target`.
///
/// # Errors
///
/// [`BuildError::NotServed`] when no stored set covers `target`, which an endpoint named.
pub fn covering_set(
    sets: &[SccpLcConsensusSetV1],
    target: u64,
) -> Result<(u64, Option<u64>), BuildError> {
    let mut ordered: Vec<(u64, u64)> = sets
        .iter()
        .map(|set| (set.valid_from_source_height, set.set_id))
        .collect();
    ordered.sort_unstable();
    let position = ordered
        .iter()
        .rposition(|(valid_from, _)| *valid_from <= target)
        .ok_or_else(|| {
            BuildError::NotServed(format!("no stored BSC set covers vote target {target}"))
        })?;
    Ok((
        ordered[position].1,
        ordered.get(position + 1).map(|(_, set_id)| *set_id),
    ))
}

/// Whether the stored set `set_id` is still fresh [`super::FRESHNESS_MARGIN_MS`] after `now_ms`:
/// a superseded set until `ws_bound_ms` after its successor's checkpoint time, the newest set
/// until `ws_bound_ms` after the newest finalized epoch checkpoint that re-announces it
/// (`head.latest_finalized`, §4.13.3).
#[must_use]
pub fn set_fresh_with_margin(
    sets: &[SccpLcConsensusSetV1],
    set_id: u64,
    light_client: &SccpLightClientV1,
    now_ms: u64,
) -> bool {
    sets.iter()
        .find(|set| set.set_id == set_id)
        .is_some_and(|set| {
            let expiry = set
                .superseded_at_source_ms
                .unwrap_or(light_client.head.latest_finalized.source_time_ms);
            fresh_with_margin(Some(expiry), light_client.params.ws_bound_ms, now_ms)
        })
}

// ---------------------------------------------------------------------------------------------
// Source
// ---------------------------------------------------------------------------------------------

/// BSC data an evidence builder reads. [`BscBuilder`] serves it from public JSON-RPC.
pub trait BscSource {
    /// Height of the latest block BSC fast finality has finalized.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn finalized_number(&self) -> Result<u64, BuildError>;

    /// Height of the latest block.
    ///
    /// # Errors
    ///
    /// Any endpoint failure.
    fn latest_number(&self) -> Result<u64, BuildError>;

    /// Hash-checked header RLPs of the blocks `numbers`, in request order.
    ///
    /// # Errors
    ///
    /// Any endpoint failure or a block that is not served.
    fn headers_at(&self, numbers: &[u64]) -> Result<Vec<Vec<u8>>, BuildError>;

    /// The block of transaction `tx_hash` and the receipt proof of the transaction.
    ///
    /// # Errors
    ///
    /// Any endpoint failure, a transaction that is not mined, or an inconsistent response.
    fn event_block(
        &self,
        tx_hash: &[u8; 32],
        max_proof_bytes: usize,
    ) -> Result<EvmEventBlockV1, BuildError>;

    /// The first vote attestation that finalizes a block in `from..=until`, with its vote.
    ///
    /// The headers up to [`ATTESTATION_SCAN`] behind `until` can carry it. All of them are
    /// looked at, in steps, because fast finality can pause: a scan that ended sooner would
    /// never get past a pause right after a set transition.
    ///
    /// # Errors
    ///
    /// Any endpoint failure, a malformed header, or no such attestation yet.
    fn finalizing_vote(
        &self,
        profile: &BscChainProfileV1,
        from: u64,
        until: u64,
    ) -> Result<(Vec<u8>, BscVoteV1), BuildError> {
        let end = until
            .saturating_add(ATTESTATION_SCAN)
            .min(self.latest_number()?);
        let mut scanned = from;
        while scanned < end {
            let step = scanned.saturating_add(ATTESTATION_SCAN).min(end);
            for header in headers(self, scanned + 1..=step)? {
                let vote = header_attestation(profile, &header)
                    .map_err(|error| BuildError::Inconsistent(format!("BSC header: {error}")))?;
                if let Some((attestation, vote)) = vote
                    && vote.finalizes_source()
                    && (from..=until).contains(&vote.source_number)
                {
                    return Ok((attestation, vote));
                }
            }
            scanned = step;
        }
        Err(BuildError::NotServed(format!(
            "a vote attestation finalizing a BSC block in {from}..={until} (searched up to \
             {scanned})"
        )))
    }
}

fn headers<S: BscSource + ?Sized>(
    source: &S,
    range: RangeInclusive<u64>,
) -> Result<Vec<Vec<u8>>, BuildError> {
    let numbers: Vec<u64> = range.collect();
    source.headers_at(&numbers)
}

/// Check that `chain` starts at the event block `event_header` and is parent-linked; returns
/// the hash of its last header.
fn check_chain(event_header: &[u8], chain: &[Vec<u8>]) -> Result<[u8; 32], BuildError> {
    let summary = |header: &[u8]| {
        header_summary(header)
            .map_err(|error| BuildError::Inconsistent(format!("BSC header: {error}")))
    };
    let first = chain
        .first()
        .ok_or_else(|| BuildError::Inconsistent("an empty BSC header chain".into()))?;
    if keccak256(&[first]) != keccak256(&[event_header]) {
        return Err(BuildError::Inconsistent(
            "the served headers do not start at the event block".into(),
        ));
    }
    let mut previous = summary(first)?;
    for header in &chain[1..] {
        let next = summary(header)?;
        if next.parent_hash != previous.hash || previous.number.checked_add(1) != Some(next.number)
        {
            return Err(BuildError::Inconsistent(format!(
                "BSC block {} does not follow block {}",
                next.number, previous.number
            )));
        }
        previous = next;
    }
    Ok(previous.hash)
}

// ---------------------------------------------------------------------------------------------
// Advance
// ---------------------------------------------------------------------------------------------

fn announced(header: &[u8]) -> Result<(Vec<BscValidatorV1>, u8), BuildError> {
    header_announced_set(header)
        .map_err(|error| BuildError::Inconsistent(format!("BSC epoch checkpoint: {error}")))
}

fn activation(checkpoint: u64, previous: &(Vec<BscValidatorV1>, u8)) -> Result<u64, BuildError> {
    activation_offset(previous.0.len(), previous.1)
        .ok()
        .and_then(|offset| checkpoint.checked_add(offset)?.checked_add(1))
        .ok_or_else(|| BuildError::Inconsistent("BSC activation height overflows".into()))
}

/// Build an advance of a light client at `head`: a transition step for every later finalized
/// epoch checkpoint that announces another set than the newest stored one, then a step from the
/// latest finalized epoch checkpoint (re-announcing the newest set) to the first block a vote
/// finalizes, stepped to `budget`. The light client measures the newest set's freshness from
/// that checkpoint (§4.13.3).
///
/// Every step verifies on its own after the ones before it, so under a `partial` budget a source
/// that fails midway yields the finished steps. A client far behind then gains ground on every
/// attempt, however slow or unreliable its endpoints are.
///
/// # Errors
///
/// Any source failure or inconsistent response, unless a `partial` budget accepts the steps
/// finished before it, or [`BuildError::UpToDate`] without a finalized epoch checkpoint beyond
/// `head`.
pub fn build_advance<S: BscSource + ?Sized>(
    source: &S,
    profile: &BscChainProfileV1,
    head: &SccpLcHeadV1,
    budget: AdvanceBudgetV1,
) -> Result<SccpLcAdvanceBytesV1, BuildError> {
    let finalized = source.finalized_number()?;
    let mut steps = Vec::new();
    let ended = collect_steps(
        source,
        profile,
        head,
        finalized,
        budget.max_items,
        &mut steps,
    );
    if steps.is_empty() || !budget.partial {
        ended?;
    }
    if steps.is_empty() {
        return Err(BuildError::UpToDate(format!(
            "no finalized BSC epoch checkpoint beyond the light client's (finalized: {finalized})"
        )));
    }
    fit_advance(steps, budget, |steps| {
        SccpLcAdvanceV1::Bsc(BscLcAdvanceV1 { steps })
    })
}

/// Push the steps of [`build_advance`], at most `max_steps`, onto `steps` as each is finished.
fn collect_steps<S: BscSource + ?Sized>(
    source: &S,
    profile: &BscChainProfileV1,
    head: &SccpLcHeadV1,
    finalized: u64,
    max_steps: usize,
    steps: &mut Vec<BscAdvanceStepV1>,
) -> Result<(), BuildError> {
    let latest_set_id = head.latest_set_id;
    let epoch = profile.epoch_length;
    // The head is a finalized checkpoint that announced the newest stored set, so only later
    // checkpoints can announce another one.
    let known = latest_set_id.max(head.latest_finalized.source_height / epoch * epoch);
    let finalized = finalized.min(known.saturating_add(epoch.saturating_mul(MAX_CHECKPOINT_WALK)));
    let mut step = |set_id, first, (attestation, vote): (Vec<u8>, BscVoteV1)| {
        steps.push(BscAdvanceStepV1 {
            headers: headers(source, first..=vote.source_number)?,
            finality: BscFinalityV1 {
                set_id,
                successor_set_id: None,
                attestation,
            },
        });
        Ok::<_, BuildError>(steps.len())
    };
    let stored = source.headers_at(&[latest_set_id.saturating_sub(epoch), latest_set_id])?;
    let mut newest = latest_set_id;
    let mut current = announced(&stored[1])?;
    let mut valid_from = activation(latest_set_id, &announced(&stored[0])?)?;
    let mut count = 0;
    let mut checkpoints = std::iter::successors(known.checked_add(epoch), |last: &u64| {
        last.checked_add(epoch)
    })
    .take_while(|height| *height <= finalized);
    // As a rule every epoch changes the set, so a longer read would mostly be wasted.
    while count < max_steps {
        let some: Vec<u64> = checkpoints.by_ref().take(max_steps - count).collect();
        if some.is_empty() {
            break;
        }
        for (height, header) in some.iter().zip(source.headers_at(&some)?) {
            let next = announced(&header)?;
            if next == current {
                continue;
            }
            let next_valid_from = activation(*height, &current)?;
            let until = height
                .saturating_add(BSC_MAX_SEGMENT_HEADERS as u64 - 1)
                .min(next_valid_from.saturating_sub(2))
                .min(finalized);
            let vote = source.finalizing_vote(profile, *height, until)?;
            count = step(newest, *height, vote)?;
            newest = *height;
            current = next;
            valid_from = next_valid_from;
            if count == max_steps {
                break;
            }
        }
    }
    // Repeating a checkpoint the head already has would verify and move nothing.
    let checkpoint = finalized / epoch * epoch;
    let refreshes = checkpoint > newest.max(head.latest_finalized.source_height);
    let from = checkpoint.max(valid_from.saturating_sub(1));
    let until = checkpoint
        .saturating_add(BSC_MAX_SEGMENT_HEADERS as u64 - 1)
        .min(finalized);
    if count < max_steps && refreshes && from <= until {
        let vote = source.finalizing_vote(profile, from, until)?;
        step(newest, checkpoint, vote)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Evidence
// ---------------------------------------------------------------------------------------------

fn proof_bytes(
    anchor: BscProofAnchorV1,
    headers: Vec<Vec<u8>>,
    block: &EvmEventBlockV1,
    event: EthereumEventSelectorV1,
) -> Result<SccpSourceProofBytesV1, BuildError> {
    SccpSourceProofV1::Bsc(BscSourceProofV1 {
        anchor,
        headers,
        transaction_index: block.transaction_index,
        receipt_proof: block.receipt_proof.clone(),
        event,
    })
    .to_bytes()
    .map_err(|error| BuildError::Inconsistent(format!("proof frame: {error}")))
}

/// A proof under a vote attestation finalizing the event block or a descendant within
/// the light client's bounded ancestry window, signed by a stored set that is still fresh.
fn finality_proof<S: BscSource + ?Sized>(
    profile: &BscChainProfileV1,
    source: &S,
    block: &EvmEventBlockV1,
    light_client: &SccpLightClientV1,
    sets: &[SccpLcConsensusSetV1],
    event: EthereumEventSelectorV1,
    now_ms: u64,
) -> Result<SccpSourceProofBytesV1, BuildError> {
    let stale = |set_id: u64| {
        BuildError::NotServed(format!(
            "the stored set {set_id} covering BSC block {} is stale or about to be",
            block.number
        ))
    };
    let (first_set, _) = covering_set(sets, block.number.saturating_add(1))?;
    if !set_fresh_with_margin(sets, first_set, light_client, now_ms) {
        return Err(stale(first_set));
    }
    let max_headers =
        u64::from(light_client.params.max_ancestry_headers).min(BSC_MAX_SEGMENT_HEADERS as u64);
    let until = block.number.saturating_add(max_headers.saturating_sub(1));
    let (attestation, vote) = source.finalizing_vote(profile, block.number, until)?;
    let chain = headers(source, block.number..=vote.source_number)?;
    if check_chain(&block.header, &chain)? != vote.source_hash {
        return Err(BuildError::Inconsistent(
            "the attestation finalizes another block than the served headers".into(),
        ));
    }
    let (set_id, successor_set_id) = covering_set(sets, vote.target_number)?;
    if !set_fresh_with_margin(sets, set_id, light_client, now_ms) {
        return Err(stale(set_id));
    }
    proof_bytes(
        BscProofAnchorV1::Finality(BscFinalityV1 {
            set_id,
            successor_set_id,
            attestation,
        }),
        chain,
        block,
        event,
    )
}

/// Evidence anchored at the stored `checkpoint` at or above the event block, with `Backfill`
/// segments when it lies more than `max_headers − 1` blocks above it.
fn checkpoint_evidence<S: BscSource + ?Sized>(
    source: &S,
    block: &EvmEventBlockV1,
    checkpoint: &SccpLcCheckpointV1,
    max_headers: u64,
    max_backfill: u64,
    event: EthereumEventSelectorV1,
) -> Result<SourceEvidenceV1, BuildError> {
    let top = checkpoint.data.source_height;
    let plan = plan_backfill(
        block.number,
        top,
        max_headers.saturating_sub(1),
        max_backfill,
    )?;
    let chain = headers(source, block.number..=top)?;
    if check_chain(&block.header, &chain)? != checkpoint.data.block_hash {
        return Err(BuildError::Inconsistent(format!(
            "the served BSC block {top} is not the stored checkpoint"
        )));
    }
    let index = |number: u64| usize::try_from(number - block.number).unwrap_or(usize::MAX);
    let backfills = plan
        .segments
        .iter()
        .map(|(first, last)| {
            backfill_bytes(SccpLcSegmentV1::Bsc(BscHeaderSegmentV1 {
                headers: chain[index(*first)..=index(*last)].to_vec(),
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SourceEvidenceV1 {
        backfills,
        proof: proof_bytes(
            BscProofAnchorV1::StoredCheckpoint(BscStoredCheckpointRefV1 {
                source_height: plan.anchor,
            }),
            chain[..=index(plan.anchor)].to_vec(),
            block,
            event,
        )?,
    })
}

/// Build the evidence of `event` in transaction `tx_hash` against the light client `taira`
/// stores (see the module documentation for the anchor order), with sets fresh at `now_ms`.
///
/// # Errors
///
/// Any source failure, or a block that neither a fresh set nor a retained checkpoint (with at
/// most [`super::MAX_BACKFILL_SEGMENTS`] backfills) reaches.
pub fn build_evidence<S: BscSource + ?Sized>(
    profile: &BscChainProfileV1,
    source: &S,
    tx_hash: &[u8; 32],
    event: EthereumEventV1,
    taira: &dyn TairaLightClientView,
    now_ms: u64,
) -> Result<SourceEvidenceV1, BuildError> {
    let light_client = taira.light_client()?;
    let bound = |param: u32| u64::from(param).min(BSC_MAX_SEGMENT_HEADERS as u64);
    let max_headers = bound(light_client.params.max_ancestry_headers);
    let max_backfill = bound(light_client.params.max_backfill_headers);
    let block = source.event_block(tx_hash, light_client.params.max_proof_bytes as usize)?;
    let selector = event.selector();
    let sets = taira.sets()?;
    let mut failures = Failures::default();
    match finality_proof(
        profile,
        source,
        &block,
        &light_client,
        &sets,
        selector,
        now_ms,
    ) {
        Ok(proof) => {
            return Ok(SourceEvidenceV1 {
                backfills: Vec::new(),
                proof,
            });
        }
        Err(error) => failures.build("from a vote attestation", &error),
    }
    let Some(checkpoint) = taira.checkpoint_covering(block.number)? else {
        failures.state(format!(
            "Taira retains no checkpoint at or above BSC block {}",
            block.number
        ));
        return Err(failures.into_error());
    };
    checkpoint_evidence(
        source,
        &block,
        &checkpoint,
        max_headers,
        max_backfill,
        selector,
    )
    .map_err(|error| {
        let top = checkpoint.data.source_height;
        failures.build(format_args!("from checkpoint {top}"), &error);
        failures.into_error()
    })
}

// ---------------------------------------------------------------------------------------------
// Public-RPC builder
// ---------------------------------------------------------------------------------------------

/// BSC evidence builder over one JSON-RPC endpoint.
pub struct BscBuilder {
    rpc: EvmClient,
    profile: BscChainProfileV1,
}

impl BscBuilder {
    /// A builder over `rpc` under the profile selected by committed Taira state.
    #[must_use]
    pub fn new(profile: BscChainProfileV1, rpc: EvmClient) -> Self {
        Self { rpc, profile }
    }

    /// Select the profile resolved from the current committed Taira cut before building.
    pub fn set_profile(&mut self, profile: BscChainProfileV1) {
        self.profile = profile;
    }
}

/// One selection per JSON-RPC endpoint.
impl SourceSelection for BscBuilder {
    fn selections(&self) -> usize {
        self.rpc.transport().endpoints().selections()
    }

    fn selection(&self) -> usize {
        self.rpc.transport().endpoints().selection()
    }

    fn select(&self, index: usize) {
        self.rpc.transport().endpoints().select(index);
    }
}

impl BscSource for BscBuilder {
    fn finalized_number(&self) -> Result<u64, BuildError> {
        Ok(self
            .rpc
            .block_by_number(BlockTag::Finalized)?
            .ok_or_else(|| BuildError::NotServed("the finalized BSC block".into()))?
            .header
            .number)
    }

    fn latest_number(&self) -> Result<u64, BuildError> {
        Ok(self.rpc.block_number()?)
    }

    fn headers_at(&self, numbers: &[u64]) -> Result<Vec<Vec<u8>>, BuildError> {
        evm_headers_at(&self.rpc, numbers)
    }

    fn event_block(
        &self,
        tx_hash: &[u8; 32],
        max_proof_bytes: usize,
    ) -> Result<EvmEventBlockV1, BuildError> {
        // Votes finalize a BSC block within seconds, and the proof itself looks for them.
        evm_event_block(&self.rpc, tx_hash, max_proof_bytes, None)
    }
}

impl SourceChainBuilder for BscBuilder {
    fn network(&self) -> SccpNetworkV1 {
        SccpNetworkV1::BscMainnet
    }

    /// The bootstrap of the latest finalized epoch checkpoint.
    fn bootstrap(&self) -> Result<SccpLcBootstrapV1, BuildError> {
        let epoch = self.profile.epoch_length;
        let checkpoint = self.finalized_number()? / epoch * epoch;
        if checkpoint < epoch {
            return Err(BuildError::NotServed(
                "two finalized BSC epoch checkpoints".into(),
            ));
        }
        let headers = self.headers_at(&[checkpoint - epoch, checkpoint])?;
        SccpLcBootstrapDataV1::Bsc(BscLcBootstrapV1 {
            previous_checkpoint_header: headers[0].clone(),
            checkpoint_header: headers[1].clone(),
        })
        .to_bootstrap()
        .map_err(|error| BuildError::Inconsistent(format!("bootstrap frame: {error}")))
    }

    fn advance(
        &self,
        light_client: &dyn TairaLightClientView,
        budget: AdvanceBudgetV1,
    ) -> Result<SccpLcAdvanceBytesV1, BuildError> {
        let head = light_client.light_client()?.head;
        build_advance(self, &self.profile, &head, budget)
    }

    fn evidence(
        &self,
        event: &SourceEventRefV1,
        light_client: &dyn TairaLightClientView,
        now_ms: u64,
    ) -> Result<SourceEvidenceV1, BuildError> {
        match event {
            SourceEventRefV1::Evm { tx_hash, event } => {
                build_evidence(&self.profile, self, tx_hash, *event, light_client, now_ms)
            }
            SourceEventRefV1::Ton { .. } | SourceEventRefV1::Solana { .. } => {
                Err(BuildError::Inconsistent("not a BSC event".into()))
            }
        }
    }
}

#[cfg(test)]
mod evidence_tests;

#[cfg(test)]
mod tests {
    use iroha_data_model::sccp::light_client::{
        SccpLcHeadV1, SccpLcPointV1, SccpLightClientParamsV1,
    };

    use super::*;
    use crate::builders::FRESHNESS_MARGIN_MS;

    fn set(set_id: u64, valid_from_source_height: u64) -> SccpLcConsensusSetV1 {
        SccpLcConsensusSetV1 {
            set_id,
            valid_from_source_height,
            superseded_at_source_ms: None,
            set_bytes: Vec::new(),
        }
    }

    #[test]
    fn covering_sets_name_their_successor() {
        let sets = vec![set(7_000, 7_176), set(5_000, 5_176), set(9_000, 9_200)];
        assert_eq!(
            covering_set(&sets, 7_100).expect("covered"),
            (5_000, Some(7_000))
        );
        assert_eq!(
            covering_set(&sets, 7_176).expect("covered"),
            (7_000, Some(9_000))
        );
        assert_eq!(covering_set(&sets, 9_500).expect("covered"), (9_000, None));
        assert!(matches!(
            covering_set(&sets, 5_000),
            Err(BuildError::NotServed(_))
        ));
        assert!(covering_set(&[], 1).is_err());
    }

    #[test]
    fn set_freshness_follows_supersession_or_the_newest_finalized_block() {
        let params = SccpLightClientParamsV1::defaults_for(SccpNetworkV1::BscMainnet)
            .expect("external network");
        let light_client = SccpLightClientV1 {
            params,
            head: SccpLcHeadV1 {
                latest_set_id: 7_000,
                latest_finalized: SccpLcPointV1 {
                    source_height: 7_500,
                    block_hash: [1; 32],
                    source_time_ms: 50_000_000,
                },
                last_progress_taira_ms: 0,
            },
            frozen: None,
            state_hash: [0; 32],
        };
        let mut old = set(5_000, 5_176);
        old.superseded_at_source_ms = Some(10_000_000);
        let sets = vec![old, set(7_000, 7_176)];
        let old_edge = 10_000_000 + params.ws_bound_ms - FRESHNESS_MARGIN_MS;
        assert!(set_fresh_with_margin(
            &sets,
            5_000,
            &light_client,
            old_edge - 1
        ));
        assert!(!set_fresh_with_margin(
            &sets,
            5_000,
            &light_client,
            old_edge
        ));
        let newest_edge = 50_000_000 + params.ws_bound_ms - FRESHNESS_MARGIN_MS;
        assert!(set_fresh_with_margin(
            &sets,
            7_000,
            &light_client,
            newest_edge - 1
        ));
        assert!(!set_fresh_with_margin(
            &sets,
            7_000,
            &light_client,
            newest_edge
        ));
        assert!(!set_fresh_with_margin(&sets, 9_000, &light_client, 0));
    }

    #[test]
    fn the_selections_are_the_endpoints_of_the_client() {
        let mut builder = BscBuilder::new(
            iroha_sccp::light_client::profile::SccpChainProfilesV1::latest().bsc,
            EvmClient::new(crate::builders::test_support::two_endpoint_transport()),
        );
        let mut selected = builder.profile;
        selected.supported_until_ms = 1;
        builder.set_profile(selected);
        assert_eq!(builder.profile, selected);
        assert_eq!(builder.selections(), 2);
        for (index, endpoint) in [(1, 1), (2, 0), (3, 1)] {
            builder.select(index);
            assert_eq!(builder.selection(), endpoint);
            assert_eq!(builder.rpc.transport().endpoints().preferred(), endpoint);
        }
    }
}
