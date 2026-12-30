//! This module contains trait implementations related to block queries
use super::*;
use crate::smartcontracts::isi::query::json_predicate::predicate_value_at_path;
use crate::{
    execution_attempt::ExecutionAttemptError,
    smartcontracts::ValidQuery,
    state::{BlockHashRead, StateReadOnly},
};
use eyre::Result;
use iroha_crypto::HashOf;
use iroha_data_model::{
    block::{BlockHeader, SharedSignedBlock, SignedBlock},
    query::{
        dsl::{CompoundPredicate, EvaluatePredicate},
        error::{CanonicalHistoryError, QueryExecutionFail},
        json::PredicateJson,
    },
};
use iroha_telemetry::metrics;
use norito::json::Value;
use std::{cell::Cell, collections::BTreeSet, num::NonZeroUsize};
const EMERGENCY_FAST_MAX_EXPLICIT_BLOCK_HEIGHTS: usize = 256;
fn block_height_from_value(value: &Value) -> Option<NonZeroUsize> {
    let height = usize::try_from(value.as_u64()?).ok()?;
    NonZeroUsize::new(height)
}
fn block_hash_from_value(value: &Value) -> Option<HashOf<BlockHeader>> {
    norito::json::from_value(value.clone()).ok()
}
fn intersect_block_candidate_heights(
    best: &mut Option<BTreeSet<NonZeroUsize>>,
    candidates: BTreeSet<NonZeroUsize>,
) {
    let Some(current) = best.take() else {
        *best = Some(candidates);
        return;
    };
    *best = Some(current.intersection(&candidates).copied().collect());
}
/// Heights of the committed blocks that `hashes` name, as the view's journal records them.
///
/// A list costs one in-order pass over the journal at most, whatever its length, where
/// resolving its hashes one by one costs a pass for each hash Kura's index does not place.
pub(super) fn committed_heights_by_hash(
    state_ro: &impl StateReadOnly,
    hashes: impl IntoIterator<Item = HashOf<BlockHeader>>,
) -> BTreeSet<NonZeroUsize> {
    journal_heights_by_hash(state_ro.block_hashes(), hashes, |hash| {
        state_ro.kura().get_block_height_by_hash(hash)
    })
}
/// Place each of `hashes` in `journal`.
///
/// `proposed` only suggests a height: it is used when the journal holds the same hash there.
/// Every other hash is looked for in one shared pass, which stops once all are placed, so the
/// result is the journal's alone, as it is for `StateReadOnly::block_height_by_hash`.
fn journal_heights_by_hash(
    journal: &dyn BlockHashRead,
    hashes: impl IntoIterator<Item = HashOf<BlockHeader>>,
    proposed: impl Fn(HashOf<BlockHeader>) -> Option<NonZeroUsize>,
) -> BTreeSet<NonZeroUsize> {
    let mut heights = BTreeSet::new();
    let mut unplaced = BTreeSet::new();
    for hash in hashes {
        match proposed(hash) {
            Some(height) if journal.get(height.get() - 1) == Some(&hash) => {
                heights.insert(height);
            }
            _ => {
                unplaced.insert(hash);
            }
        }
    }
    if unplaced.is_empty() {
        return heights;
    }
    for (index, candidate) in journal.iter().enumerate() {
        if unplaced.remove(candidate) {
            if let Some(height) = index.checked_add(1).and_then(NonZeroUsize::new) {
                heights.insert(height);
            }
            if unplaced.is_empty() {
                break;
            }
        }
    }
    heights
}
fn block_candidate_heights(
    predicate: &PredicateJson,
    state_ro: &impl StateReadOnly,
    is_height_field: impl Fn(&str) -> bool,
    is_hash_field: impl Fn(&str) -> bool,
) -> Option<BTreeSet<NonZeroUsize>> {
    let mut best = None;
    for cond in &predicate.equals {
        if is_height_field(&cond.field) {
            intersect_block_candidate_heights(
                &mut best,
                block_height_from_value(&cond.value).into_iter().collect(),
            );
            continue;
        }
        if is_hash_field(&cond.field) {
            if state_ro.kura().emergency_fast_startup_enabled() {
                continue;
            }
            intersect_block_candidate_heights(
                &mut best,
                block_hash_from_value(&cond.value)
                    .and_then(|hash| state_ro.block_height_by_hash(hash))
                    .into_iter()
                    .collect(),
            );
        }
    }
    for cond in &predicate.r#in {
        if is_height_field(&cond.field) {
            intersect_block_candidate_heights(
                &mut best,
                cond.values
                    .iter()
                    .filter_map(block_height_from_value)
                    .collect(),
            );
            continue;
        }
        if is_hash_field(&cond.field) {
            if state_ro.kura().emergency_fast_startup_enabled() {
                continue;
            }
            intersect_block_candidate_heights(
                &mut best,
                committed_heights_by_hash(
                    state_ro,
                    cond.values.iter().filter_map(block_hash_from_value),
                ),
            );
        }
    }
    best
}
fn enforce_emergency_fast_block_query_bound(
    state_ro: &impl StateReadOnly,
    candidate_heights: Option<&BTreeSet<NonZeroUsize>>,
) -> Result<(), QueryExecutionFail> {
    if !state_ro.kura().emergency_fast_startup_enabled() {
        return Ok(());
    }
    let Some(candidate_heights) = candidate_heights else {
        return Err(QueryExecutionFail::Conversion(
            "emergency Fast mode requires block-history queries to include an explicit numeric height filter; restart in Strict mode for unbounded or hash-only history queries"
                .to_owned(),
        ));
    };
    if candidate_heights.len() > EMERGENCY_FAST_MAX_EXPLICIT_BLOCK_HEIGHTS {
        return Err(QueryExecutionFail::GasBudgetExceeded);
    }
    Ok(())
}
/// Refuse a list that names an archived block, before its body is called unavailable.
///
/// Such a refusal is final: the caller must not ask again. Nothing is archived on a network
/// without the signed Taira boundary.
fn require_readable_blocks(
    state_ro: &impl StateReadOnly,
    candidate_heights: &BTreeSet<NonZeroUsize>,
) -> Result<(), QueryExecutionFail> {
    candidate_heights
        .first()
        .map_or(Ok(()), |lowest| state_ro.kura().require_readable(*lowest))
}
fn predicate_value_equals_hash(value: &Value, expected: HashOf<BlockHeader>) -> bool {
    value
        .as_str()
        .is_some_and(|raw| raw == expected.to_string())
        || block_hash_from_value(value).is_some_and(|hash| hash == expected)
}
fn predicate_values_contain_hash(values: &[Value], expected: HashOf<BlockHeader>) -> bool {
    values
        .iter()
        .any(|value| predicate_value_equals_hash(value, expected))
}
fn block_header_alias_equals(header: &BlockHeader, field: &str, value: &Value) -> Option<bool> {
    match field {
        "height" => Some(value.as_u64() == Some(header.height().get())),
        "hash" | "block_hash" => Some(predicate_value_equals_hash(value, header.hash())),
        _ => None,
    }
}
fn signed_block_alias_equals(block: &SignedBlock, field: &str, value: &Value) -> Option<bool> {
    match field {
        "height" | "header.height" | "payload.header.height" => {
            Some(value.as_u64() == Some(block.header().height().get()))
        }
        "hash" | "block_hash" | "header.hash" => {
            Some(predicate_value_equals_hash(value, block.hash()))
        }
        _ => None,
    }
}
fn block_header_alias_in(header: &BlockHeader, field: &str, values: &[Value]) -> Option<bool> {
    match field {
        "height" => Some(
            values
                .iter()
                .any(|value| value.as_u64() == Some(header.height().get())),
        ),
        "hash" | "block_hash" => Some(predicate_values_contain_hash(values, header.hash())),
        _ => None,
    }
}
fn signed_block_alias_in(block: &SignedBlock, field: &str, values: &[Value]) -> Option<bool> {
    match field {
        "height" | "header.height" | "payload.header.height" => Some(
            values
                .iter()
                .any(|value| value.as_u64() == Some(block.header().height().get())),
        ),
        "hash" | "block_hash" | "header.hash" => {
            Some(predicate_values_contain_hash(values, block.hash()))
        }
        _ => None,
    }
}
fn block_header_alias_exists(field: &str) -> bool {
    matches!(field, "height" | "hash" | "block_hash")
}
fn signed_block_alias_exists(field: &str) -> bool {
    matches!(
        field,
        "height"
            | "header.height"
            | "payload.header.height"
            | "hash"
            | "block_hash"
            | "header.hash"
    )
}
fn block_header_json_value<'a>(
    cache: &'a mut Option<Value>,
    header: &BlockHeader,
) -> Option<&'a Value> {
    if cache.is_none() {
        *cache = norito::json::to_value(header).ok();
    }
    cache.as_ref()
}
fn signed_block_json_value<'a>(
    cache: &'a mut Option<Value>,
    block: &SignedBlock,
) -> Option<&'a Value> {
    if cache.is_none() {
        *cache = norito::json::to_value(block).ok();
    }
    cache.as_ref()
}
fn predicate_matches_block_header(predicate: &PredicateJson, header: &BlockHeader) -> bool {
    let mut header_json = None;
    for cond in &predicate.equals {
        if let Some(matches) = block_header_alias_equals(header, &cond.field, &cond.value) {
            if !matches {
                return false;
            }
            continue;
        }
        let Some(value) = block_header_json_value(&mut header_json, header) else {
            continue;
        };
        let Some(actual) = predicate_value_at_path(value, &cond.field) else {
            return false;
        };
        if actual != &cond.value {
            return false;
        }
    }
    for cond in &predicate.r#in {
        if let Some(matches) = block_header_alias_in(header, &cond.field, &cond.values) {
            if !matches {
                return false;
            }
            continue;
        }
        let Some(value) = block_header_json_value(&mut header_json, header) else {
            continue;
        };
        let Some(actual) = predicate_value_at_path(value, &cond.field) else {
            return false;
        };
        if !cond.values.iter().any(|candidate| candidate == actual) {
            return false;
        }
    }
    for field in &predicate.exists {
        if block_header_alias_exists(field) {
            continue;
        }
        let Some(value) = block_header_json_value(&mut header_json, header) else {
            continue;
        };
        let Some(actual) = predicate_value_at_path(value, field) else {
            return false;
        };
        if actual.is_null() {
            return false;
        }
    }
    true
}
fn predicate_matches_signed_block(predicate: &PredicateJson, block: &SignedBlock) -> bool {
    let mut block_json = None;
    for cond in &predicate.equals {
        if let Some(matches) = signed_block_alias_equals(block, &cond.field, &cond.value) {
            if !matches {
                return false;
            }
            continue;
        }
        let Some(value) = signed_block_json_value(&mut block_json, block) else {
            continue;
        };
        let Some(actual) = predicate_value_at_path(value, &cond.field) else {
            return false;
        };
        if actual != &cond.value {
            return false;
        }
    }
    for cond in &predicate.r#in {
        if let Some(matches) = signed_block_alias_in(block, &cond.field, &cond.values) {
            if !matches {
                return false;
            }
            continue;
        }
        let Some(value) = signed_block_json_value(&mut block_json, block) else {
            continue;
        };
        let Some(actual) = predicate_value_at_path(value, &cond.field) else {
            return false;
        };
        if !cond.values.iter().any(|candidate| candidate == actual) {
            return false;
        }
    }
    for field in &predicate.exists {
        if signed_block_alias_exists(field) {
            continue;
        }
        let Some(value) = signed_block_json_value(&mut block_json, block) else {
            continue;
        };
        let Some(actual) = predicate_value_at_path(value, field) else {
            return false;
        };
        if actual.is_null() {
            return false;
        }
    }
    true
}
/// One canonical body of a block-query walk, or the reason it cannot be read.
type WalkedBlock = Result<SharedSignedBlock, ExecutionAttemptError<CanonicalHistoryError>>;
/// The canonical bodies a block query visits, newest first. Each is read when it is pulled.
type HistoryWalk<'a> = Box<dyn Iterator<Item = WalkedBlock> + 'a>;
/// The first canonical-history failure met while block rows were read on demand.
///
/// A row iterator cannot return an error. It ends instead and leaves the failure here. Whoever
/// consumed the rows calls [`Self::take`] before using anything built from them: the rows
/// above the failed body are a prefix, not the query's result.
#[derive(Default)]
pub(crate) struct HistoryFault(Cell<Option<ExecutionAttemptError<QueryExecutionFail>>>);
impl HistoryFault {
    fn record(&self, error: ExecutionAttemptError<CanonicalHistoryError>) {
        self.0.set(Some(
            error.map_rejection(QueryExecutionFail::CanonicalHistory),
        ));
    }
    /// The failure that ended the rows, if one did. The slot is empty afterwards.
    pub(crate) fn take(&self) -> Option<ExecutionAttemptError<QueryExecutionFail>> {
        self.0.take()
    }
}
/// Rows of a block query, built from one canonical body at a time.
///
/// A body is dropped as soon as its row is built or the predicate rejects it, so the walk
/// holds one body however long the chain is, and reads only as far as its consumer pulls.
/// The first body that cannot be read ends the rows and is left in `fault`.
struct OnDemandRows<'a, B, R> {
    blocks: B,
    row: R,
    fault: &'a HistoryFault,
    done: bool,
}
impl<B, R, T> Iterator for OnDemandRows<'_, B, R>
where
    B: Iterator<Item = WalkedBlock>,
    R: FnMut(SharedSignedBlock) -> Option<T>,
{
    type Item = T;
    fn next(&mut self) -> Option<T> {
        while !self.done {
            match self.blocks.next() {
                Some(Ok(block)) => {
                    // TODO: a body the predicate rejects is read and decoded without a charge,
                    // so a predicate that matches nothing still walks the readable chain, one
                    // body at a time. Charging rejected bodies changes which contract queries
                    // exhaust their gas: that needs a governed execution definition.
                    if let Some(row) = (self.row)(block) {
                        return Some(row);
                    }
                }
                Some(Err(error)) => {
                    self.done = true;
                    self.fault.record(error);
                }
                None => self.done = true,
            }
        }
        None
    }
}
/// Check a block query's height bounds, then describe its walk without reading a body.
fn history_walk(
    state_ro: &impl StateReadOnly,
    candidate_heights: Option<BTreeSet<NonZeroUsize>>,
) -> Result<HistoryWalk<'_>, QueryExecutionFail> {
    enforce_emergency_fast_block_query_bound(state_ro, candidate_heights.as_ref())?;
    if let Some(candidate_heights) = candidate_heights {
        require_readable_blocks(state_ro, &candidate_heights)?;
        return Ok(Box::new(
            candidate_heights
                .into_iter()
                .filter(move |height| height.get() <= state_ro.height())
                .rev()
                .map(move |height| state_ro.canonical_block_by_height(height)),
        ));
    }
    // CONSENSUS RULE CHANGE: the list ends at the first block this release can read. That is
    // block 1 on every network without the signed Taira boundary.
    Ok(Box::new(
        state_ro
            .all_blocks(state_ro.kura().first_readable_height())
            .rev(),
    ))
}
/// The bodies a `FindBlocks` request visits, newest first, and the test that makes a body
/// its row.
///
/// # Errors
/// Returns the emergency Fast bound or the archived-height refusal. No body is read here.
fn find_blocks_walk(
    filter: CompoundPredicate<SignedBlock>,
    state_ro: &impl StateReadOnly,
) -> Result<
    (
        HistoryWalk<'_>,
        impl FnMut(SharedSignedBlock) -> Option<SignedBlock>,
    ),
    QueryExecutionFail,
> {
    let predicate_json = filter
        .json_payload()
        .and_then(|raw| norito::json::from_str::<PredicateJson>(raw).ok());
    let candidate_heights = predicate_json.as_ref().and_then(|predicate| {
        block_candidate_heights(
            predicate,
            state_ro,
            |field| matches!(field, "height" | "header.height" | "payload.header.height"),
            |field| matches!(field, "hash" | "block_hash" | "header.hash"),
        )
    });
    let blocks = history_walk(state_ro, candidate_heights)?;
    Ok((blocks, move |block: SharedSignedBlock| {
        predicate_json
            .as_ref()
            .map_or_else(
                || filter.applies(block.as_ref()),
                |predicate| predicate_matches_signed_block(predicate, &block),
            )
            .then(|| block.as_ref().clone())
    }))
}
/// `FindBlocks` rows in descending height order, each body read when its row is pulled.
///
/// # Errors
/// Returns the emergency Fast bound or the archived-height refusal before any body is read.
/// A body that cannot be read later ends the rows and is reported through `fault`.
pub(crate) fn find_blocks_on_demand(
    filter: CompoundPredicate<SignedBlock>,
    state_ro: &impl StateReadOnly,
    fault: &HistoryFault,
) -> Result<impl Iterator<Item = SignedBlock>, ExecutionAttemptError<QueryExecutionFail>> {
    let (blocks, row) = find_blocks_walk(filter, state_ro)?;
    Ok(OnDemandRows {
        blocks,
        row,
        fault,
        done: false,
    })
}
/// The bodies a `FindBlockHeaders` request visits, newest first, and the test that makes a
/// body's header its row.
///
/// # Errors
/// Returns the emergency Fast bound or the archived-height refusal. No body is read here.
fn find_block_headers_walk(
    filter: CompoundPredicate<BlockHeader>,
    state_ro: &impl StateReadOnly,
) -> Result<
    (
        HistoryWalk<'_>,
        impl FnMut(SharedSignedBlock) -> Option<BlockHeader>,
    ),
    QueryExecutionFail,
> {
    let predicate_json = filter
        .json_payload()
        .and_then(|raw| norito::json::from_str::<PredicateJson>(raw).ok());
    let candidate_heights = predicate_json.as_ref().and_then(|predicate| {
        block_candidate_heights(
            predicate,
            state_ro,
            |field| field == "height",
            |field| matches!(field, "hash" | "block_hash"),
        )
    });
    let blocks = history_walk(state_ro, candidate_heights)?;
    Ok((blocks, move |block: SharedSignedBlock| {
        let header = block.header();
        let matches = predicate_json.as_ref().map_or_else(
            || filter.applies(&header),
            |predicate| predicate_matches_block_header(predicate, &header),
        );
        matches.then_some(header)
    }))
}
/// `FindBlockHeaders` rows in descending height order, each body read when its row is
/// pulled and dropped once its header is copied.
///
/// # Errors
/// Returns the emergency Fast bound or the archived-height refusal before any body is read.
/// A body that cannot be read later ends the rows and is reported through `fault`.
pub(crate) fn find_block_headers_on_demand(
    filter: CompoundPredicate<BlockHeader>,
    state_ro: &impl StateReadOnly,
    fault: &HistoryFault,
) -> Result<impl Iterator<Item = BlockHeader>, ExecutionAttemptError<QueryExecutionFail>> {
    let (blocks, row) = find_block_headers_walk(filter, state_ro)?;
    Ok(OnDemandRows {
        blocks,
        row,
        fault,
        done: false,
    })
}
/// One visited body of a walk that is handed over whole: its row, when the predicate kept
/// it, and the pool charge its storage read stands for.
type WalkedRow<T> = (Option<T>, Option<iroha_allocation::AllocationReservation>);
/// Run a whole block-query walk for a caller that cannot learn of a failure once it holds
/// rows, and hand it over with the pool charge of every body it read back from storage.
///
/// One body is resident at a time. A body that Kura read back from storage was charged to
/// the view's execution pool for its shared control. When that body is dropped, the same
/// amount is reserved again and stays reserved until the returned rows pass the body or are
/// dropped, whether the predicate kept its row or not. The pool therefore refuses a walk at
/// the body, and with the refusal, at which it would refuse a reader that kept every body
/// resident: what one such request reads and keeps is bounded by the pool, not by the
/// length of the chain. A body served from Kura's body cache costs the pool nothing.
///
/// # Errors
/// Returns the first canonical-history failure, or the pool's refusal, before any row.
fn rows_with_walk_charges<T>(
    state_ro: &impl StateReadOnly,
    blocks: impl Iterator<Item = WalkedBlock>,
    mut row: impl FnMut(SharedSignedBlock) -> Option<T>,
) -> Result<impl Iterator<Item = T>, ExecutionAttemptError<QueryExecutionFail>> {
    let pool = state_ro.execution_budget();
    let mut walked: Vec<WalkedRow<T>> = Vec::new();
    for block in blocks {
        let block =
            block.map_err(|error| error.map_rejection(QueryExecutionFail::CanonicalHistory))?;
        let read_back = !state_ro.kura().is_cached_body(&block);
        // The body is dropped inside `row`. Its charge is taken after that, so the walk
        // never needs room for a body and its charge at once.
        let kept = row(block);
        let charge = if read_back {
            Some(
                pool.try_reserve(SharedSignedBlock::allocation_layout())
                    .map_err(|refusal| ExecutionAttemptError::Deferred(refusal.into()))?,
            )
        } else {
            None
        };
        if kept.is_some() || charge.is_some() {
            walked.push((kept, charge));
        }
    }
    Ok(walked.into_iter().filter_map(|(kept, _charge)| kept))
}
impl ValidQuery<ExecutionAttemptError<QueryExecutionFail>> for FindBlocks {
    #[metrics(+"find_blocks")]
    fn execute(
        self,
        filter: CompoundPredicate<SignedBlock>,
        state_ro: &impl StateReadOnly,
    ) -> Result<impl Iterator<Item = Self::Item>, ExecutionAttemptError<QueryExecutionFail>> {
        let (blocks, row) = find_blocks_walk(filter, state_ro)?;
        rows_with_walk_charges(state_ro, blocks, row)
    }
}
impl ValidQuery<ExecutionAttemptError<QueryExecutionFail>> for FindBlockHeaders {
    #[metrics(+"find_block_headers")]
    fn execute(
        self,
        filter: CompoundPredicate<BlockHeader>,
        state_ro: &impl StateReadOnly,
    ) -> Result<impl Iterator<Item = Self::Item>, ExecutionAttemptError<QueryExecutionFail>> {
        let (blocks, row) = find_block_headers_walk(filter, state_ro)?;
        rows_with_walk_charges(state_ro, blocks, row)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::{BlockHashIter, World},
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_primitives::nonzero;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[test]
    fn block_candidate_heights_are_intersected() {
        let mut candidates = None;
        intersect_block_candidate_heights(
            &mut candidates,
            BTreeSet::from([nonzero!(1_usize), nonzero!(2_usize)]),
        );
        intersect_block_candidate_heights(
            &mut candidates,
            BTreeSet::from([nonzero!(2_usize), nonzero!(3_usize)]),
        );
        assert_eq!(candidates, Some(BTreeSet::from([nonzero!(2_usize)])));
    }
    #[test]
    fn on_demand_rows_end_at_the_first_unreadable_body_and_keep_its_failure() {
        let unavailable = |height| -> WalkedBlock {
            Err(ExecutionAttemptError::Rejected(
                CanonicalHistoryError::BodyUnavailable {
                    height,
                    expected_hash: HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([7])),
                },
            ))
        };
        let fault = HistoryFault::default();
        let mut pulled = 0_u32;
        {
            let mut rows = OnDemandRows {
                blocks: [unavailable(9), unavailable(8)]
                    .into_iter()
                    .inspect(|_| pulled += 1),
                row: |_block: SharedSignedBlock| Some(()),
                fault: &fault,
                done: false,
            };
            assert!(rows.next().is_none());
            assert!(rows.next().is_none());
        }
        assert_eq!(pulled, 1, "nothing below the failed body is read");
        assert!(matches!(
            fault.take(),
            Some(ExecutionAttemptError::Rejected(
                QueryExecutionFail::CanonicalHistory(CanonicalHistoryError::BodyUnavailable {
                    height: 9,
                    ..
                })
            ))
        ));
        assert!(fault.take().is_none(), "the failure is handed over once");
    }
    fn test_hash(seed: u8) -> HashOf<BlockHeader> {
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([seed]))
    }
    /// A journal that counts how often it is walked in order.
    struct WalkCountedJournal {
        hashes: Vec<HashOf<BlockHeader>>,
        walks: AtomicUsize,
    }
    impl BlockHashRead for WalkCountedJournal {
        fn hash_count(&self) -> usize {
            self.hashes.len()
        }
        fn hash_at(&self, index: usize) -> Option<&HashOf<BlockHeader>> {
            self.hashes.get(index)
        }
        fn hash_range(&self, start: usize, end: usize) -> BlockHashIter<'_> {
            self.walks.fetch_add(1, Ordering::Relaxed);
            BlockHashRead::hash_range(&self.hashes, start, end)
        }
    }
    #[test]
    fn listed_hashes_resolve_through_the_journal_whatever_the_index_proposes() {
        let journal: Vec<_> = (1..=4).map(test_hash).collect();
        let listed = [journal[3], test_hash(9), journal[0], journal[3]];
        let expected = BTreeSet::from([nonzero!(1_usize), nonzero!(4_usize)]);
        let exact = |hash: HashOf<BlockHeader>| {
            journal
                .iter()
                .position(|candidate| *candidate == hash)
                .and_then(|index| NonZeroUsize::new(index + 1))
        };
        assert_eq!(
            journal_heights_by_hash(&journal, listed, |_| None),
            expected
        );
        assert_eq!(journal_heights_by_hash(&journal, listed, exact), expected);
        for misplaced in [nonzero!(2_usize), nonzero!(99_usize)] {
            assert_eq!(
                journal_heights_by_hash(&journal, listed, |_| Some(misplaced)),
                expected
            );
        }
    }
    #[test]
    fn a_list_of_block_hashes_walks_the_journal_once_at_most() {
        let journal = WalkCountedJournal {
            hashes: (1..=4).map(test_hash).collect(),
            walks: AtomicUsize::new(0),
        };
        let unknown = (10..=40).map(test_hash);
        assert!(journal_heights_by_hash(&journal, unknown, |_| None).is_empty());
        assert_eq!(journal.walks.load(Ordering::Relaxed), 1);

        let placed = [journal.hashes[1], journal.hashes[2]];
        let indexed = |hash: HashOf<BlockHeader>| {
            journal
                .hashes
                .iter()
                .position(|candidate| *candidate == hash)
                .and_then(|index| NonZeroUsize::new(index + 1))
        };
        assert_eq!(
            journal_heights_by_hash(&journal, placed, indexed),
            BTreeSet::from([nonzero!(2_usize), nonzero!(3_usize)])
        );
        assert_eq!(
            journal.walks.load(Ordering::Relaxed),
            1,
            "hashes the index places need no walk"
        );
    }
    #[test]
    fn committed_heights_by_hash_agrees_with_the_single_lookup() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let view = chain.state().view();
        let committed: Vec<_> = view.block_hashes().iter().copied().collect();
        let listed = [committed[2], test_hash(42), committed[0], committed[2]];
        let one_by_one: BTreeSet<_> = listed
            .iter()
            .filter_map(|hash| view.block_height_by_hash(*hash))
            .collect();
        assert_eq!(
            one_by_one,
            BTreeSet::from([nonzero!(1_usize), nonzero!(3_usize)])
        );
        assert_eq!(committed_heights_by_hash(&view, listed), one_by_one);
    }
    /// A chain of three blocks, none of whose bodies is left in Kura's body cache.
    fn chain_read_back_from_storage() -> CertifiedTestChain {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        for height in [nonzero!(1_usize), nonzero!(2_usize), nonzero!(3_usize)] {
            chain
                .kura()
                .forget_cached_block_for_testing(height)
                .expect("forget one cached canonical body");
        }
        chain
    }
    /// The pool refused one shared block control, and nothing else.
    fn assert_pool_refused_one_control(
        refused: Option<ExecutionAttemptError<QueryExecutionFail>>,
        pool: &iroha_allocation::AllocationBudget,
    ) {
        let Some(ExecutionAttemptError::Deferred(local)) = refused else {
            panic!("a pool that cannot fund the walk defers it");
        };
        assert!(matches!(
            local.allocation_refusal(),
            Some(iroha_allocation::AllocationRefusal::Capacity {
                requested_bytes,
                release,
                ..
            }) if *requested_bytes == SharedSignedBlock::allocation_layout().size()
                && pool.is_source_of(release)
        ));
    }
    #[test]
    fn a_walk_handed_over_whole_is_funded_by_one_control_for_each_body_read_back() {
        // Keep old State generations from changing the exact pool baseline.
        let _retirement_pin = crossbeam_epoch::pin();
        let chain = chain_read_back_from_storage();
        let view = chain.state().view();
        let pool = view.execution_budget();
        let control = SharedSignedBlock::allocation_layout().size();
        let baseline = pool.reserved_bytes();
        let original_limit = pool.limit_bytes();

        // Room for exactly three controls serves the three blocks. Each body read back keeps
        // one control reserved until its row is taken.
        pool.set_limit_bytes(baseline + 3 * control);
        let mut headers = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view)
            .expect("three bodies fit three controls");
        assert_eq!(pool.reserved_bytes(), baseline + 3 * control);
        assert_eq!(headers.next().map(|header| header.height().get()), Some(3));
        assert_eq!(pool.reserved_bytes(), baseline + 2 * control);
        assert_eq!(headers.count(), 2);
        assert_eq!(pool.reserved_bytes(), baseline);
        assert_eq!(
            ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &view)
                .expect("three bodies fit three controls")
                .count(),
            3
        );
        assert_eq!(pool.reserved_bytes(), baseline);

        // One byte less and the pool refuses the third body, for blocks and for headers.
        pool.set_limit_bytes(baseline + 3 * control - 1);
        assert_pool_refused_one_control(
            ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &view).err(),
            &pool,
        );
        assert_eq!(pool.reserved_bytes(), baseline);
        assert_pool_refused_one_control(
            ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view).err(),
            &pool,
        );
        assert_eq!(pool.reserved_bytes(), baseline);
        pool.set_limit_bytes(original_limit);
    }
    #[test]
    fn a_body_the_predicate_rejects_keeps_its_charge_until_the_walk_is_handed_over() {
        // Keep old State generations from changing the exact pool baseline.
        let _retirement_pin = crossbeam_epoch::pin();
        let chain = chain_read_back_from_storage();
        let view = chain.state().view();
        let pool = view.execution_budget();
        let control = SharedSignedBlock::allocation_layout().size();
        let baseline = pool.reserved_bytes();
        let original_limit = pool.limit_bytes();
        let walk = || view.all_blocks(nonzero!(1_usize)).rev();
        let reject = |_body: SharedSignedBlock| None::<BlockHeader>;

        pool.set_limit_bytes(baseline + 3 * control);
        let mut rows =
            rows_with_walk_charges(&view, walk(), reject).expect("three bodies fit three controls");
        assert_eq!(pool.reserved_bytes(), baseline + 3 * control);
        assert!(rows.next().is_none());
        assert_eq!(pool.reserved_bytes(), baseline);

        // A walk that keeps no row is still bounded by the pool.
        pool.set_limit_bytes(baseline + 3 * control - 1);
        assert_pool_refused_one_control(rows_with_walk_charges(&view, walk(), reject).err(), &pool);
        assert_eq!(pool.reserved_bytes(), baseline);
        pool.set_limit_bytes(original_limit);
    }
    #[test]
    fn a_walk_over_cached_bodies_needs_no_room_in_the_pool() {
        // Keep old State generations from changing the exact pool baseline.
        let _retirement_pin = crossbeam_epoch::pin();
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let view = chain.state().view();
        let pool = view.execution_budget();
        let baseline = pool.reserved_bytes();
        let original_limit = pool.limit_bytes();

        pool.set_limit_bytes(baseline);
        let heights: Vec<_> = ValidQuery::execute(FindBlockHeaders, CompoundPredicate::PASS, &view)
            .expect("cached bodies cost the pool nothing")
            .map(|header| header.height().get())
            .collect();
        assert_eq!(heights, vec![3, 2, 1]);
        assert_eq!(
            ValidQuery::execute(FindBlocks, CompoundPredicate::PASS, &view)
                .expect("cached bodies cost the pool nothing")
                .count(),
            3
        );
        assert_eq!(pool.reserved_bytes(), baseline);
        pool.set_limit_bytes(original_limit);
    }
}
