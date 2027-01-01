//! Block-local CPU preparation for the state-independent portion of native transfers.

mod accounts;
use super::{
    Hash, PoseidonDigestScratch, TransferDeltaTranscript, append_transfer_fields, halo2_poseidon,
};
use crate::block::ahead::{Ahead, Batches};
use accounts::Accounts;
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::{
    asset::instructions::TransferAsset,
    isi::TransferBox,
    transaction::{Executable, SignedTransaction},
};
use rayon::{ThreadPool, prelude::*};
#[cfg(feature = "iroha-core-tests")]
use std::sync::atomic::AtomicBool;
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicU64, Ordering},
};

/// Lets a benchmark compare both schedules in one program: with it neither digests nor
/// signature equations start before State reaches them. Node builds do not contain it.
#[cfg(feature = "iroha-core-tests")]
pub(crate) static STAGING_DISABLED: AtomicBool = AtomicBool::new(false);

// Cover a full large proposal. The separate process-wide scratch pool fits two
// concurrent 20,000-payment plans without consuming State execution credits.
const MAX_PAYMENTS: usize = 32_768;
const MAX_WORDS: usize = 40;
/// Staged rows per pool job. A worker returns to State's requests within about a millisecond,
/// while most rows still share one absorbed prefix.
const STAGED_ROWS: usize = 64;
const _: () = assert!(MAX_PAYMENTS <= u16::MAX as usize && MAX_WORDS <= u8::MAX as usize);
static PREPARATION_BUDGET: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(16 * 1024 * 1024));

/// One digest, written once by whichever thread hashes the row and readable by all.
///
/// A run is shared while the pool completes it, and an unfinished row is only a miss. The
/// charged row has no room for a separate flag. [`Hash::prehashed`] always sets the lowest bit
/// of the last byte, so the last word of a digest is never zero and marks it complete.
#[derive(Default)]
struct DigestCell([AtomicU64; 4]);

impl DigestCell {
    fn set(&self, digest: Hash) {
        #[cfg(test)]
        assert!(self.get().is_none(), "completed payment hashed twice");
        let bytes = <[u8; Hash::LENGTH]>::from(digest);
        // The mark is stored last and releases the words before it.
        for (cell, word) in self.0.iter().zip(bytes.as_chunks::<8>().0) {
            cell.store(u64::from_ne_bytes(*word), Ordering::Release);
        }
    }

    fn get(&self) -> Option<Hash> {
        let [a, b, c, mark] = &self.0;
        let mark = mark.load(Ordering::Acquire);
        if mark == 0 {
            return None;
        }
        let [a, b, c] = [a, b, c].map(|word| word.load(Ordering::Relaxed));
        let mut bytes = [0; Hash::LENGTH];
        for (to, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip([a, b, c, mark]) {
            *to = word.to_ne_bytes();
        }
        Some(Hash::prehashed(bytes))
    }
}

struct PaymentDigest {
    call: Hash,
    words: [u64; MAX_WORDS],
    /// Position before prefix sorting. Only a complete, unfiltered staged
    /// plan uses this to recheck the original frozen call at every ordinal.
    ordinal: u16,
    // A byte covers the fixed preimage. On 64-bit hosts this saves eight
    // bytes per row, enough for the optional call index below.
    len: u8,
    digest: DigestCell,
}

impl PaymentDigest {
    fn packed(&self) -> &[u64] {
        &self.words[..usize::from(self.len)]
    }

    // A 32-byte call hash and the byte delimiter occupy the last five words.
    // Rounding down to a whole sponge block also works for unaligned fields.
    fn prefix(&self) -> &[[u64; 2]] {
        self.words[..usize::from(self.len.saturating_sub(5))]
            .as_chunks::<2>()
            .0
    }

    /// Complete exactly one occurrence.
    fn finish(&self, state: &halo2_poseidon::PoseidonWordPrefix, depth: usize) {
        self.digest.set(Hash::prehashed(
            state.hash_suffix(&self.packed()[2 * depth..]),
        ));
    }
}

/// Absorb each common prefix once in both schedules. Rows that end at the same depth or
/// branch apart are split into parallel jobs of `grain` rows.
fn hash_payment_chunk(
    rows: &[PaymentDigest],
    state: halo2_poseidon::PoseidonWordPrefix,
    depth: usize,
    grain: usize,
) {
    // A singleton has no more shared work. Finish directly from the
    // inherited state without comparing its remaining pairs to themselves.
    if let [row] = rows {
        row.finish(&state, depth);
        return;
    }
    let Some((first, last)) = rows.first().zip(rows.last()) else {
        return;
    };
    let first = &first.prefix()[depth..];
    let last = &last.prefix()[depth..];
    let common = first.iter().zip(last).take_while(|(a, b)| a == b).count();
    let state = state.extend(&first[..common]);
    let shared = depth + common;
    if common == first.len() && common == last.len() {
        let finish = |row: &PaymentDigest| row.finish(&state, shared);
        if rows.len() > grain {
            rows.par_chunks(grain)
                .for_each(|chunk| chunk.iter().for_each(finish));
        } else {
            rows.iter().for_each(finish);
        }
        return;
    }
    // None groups the rows that end here. Every other child shares at least
    // one more pair, so recursion is bounded by the packed preimage width.
    let same_branch =
        |a: &PaymentDigest, b: &PaymentDigest| a.prefix().get(shared) == b.prefix().get(shared);
    let visit = |chunk: &[PaymentDigest]| hash_payment_chunk(chunk, state, shared, grain);
    if rows.len() > grain {
        rows.par_chunk_by(same_branch).for_each(visit);
    } else {
        rows.chunk_by(same_branch).for_each(visit);
    }
}

fn sort_payments(rows: &mut [PaymentDigest]) {
    rows.sort_unstable_by(|left, right| left.prefix().cmp(right.prefix()));
}

/// Hash sorted rows, dividing them among the workers of `pool`.
fn hash_payments(rows: &[PaymentDigest], pool: Option<&ThreadPool>) {
    let initial = halo2_poseidon::PoseidonWordPrefix::new(&[]);
    match pool {
        Some(pool) if rows.len() > 1 && pool.current_num_threads() > 1 => {
            let grain = rows.len().div_ceil(pool.current_num_threads()).clamp(1, 32);
            pool.install(|| hash_payment_chunk(rows, initial, 0, grain));
        }
        _ => hash_payment_chunk(rows, initial, 0, usize::MAX),
    }
}

/// Locally computed hashes, retained only through validation of the original block.
///
/// A staged plan shares its runs with the pool jobs that complete them. Dropping the plan
/// cancels the rest and returns every charge before the drop ends.
#[derive(Default)]
pub(crate) struct PreparedTransferDigests(
    Option<Arc<DigestRuns>>,
    Accounts,
    Option<Ahead<DigestRuns>>,
);

/// Execution makes the first run ready before the first input and joins the
/// second after the lead. Both row buffers precede either optional index.
struct DigestRuns {
    first: DigestRun,
    rest: Option<DigestRun>,
    /// Test-only fault, taken from the State thread that stages the runs.
    #[cfg(test)]
    panic: bool,
}

impl DigestRuns {
    /// The rows of the first run and then those of the second, in the order of their batches.
    fn batches(&self) -> impl Iterator<Item = &[PaymentDigest]> {
        std::iter::once(&self.first)
            .chain(&self.rest)
            .flat_map(|run| run.rows.as_slice().chunks(STAGED_ROWS))
    }
}

impl Batches for DigestRuns {
    fn count(&self) -> usize {
        self.batches().count()
    }

    fn run(&self, batch: usize) {
        #[cfg(test)]
        if self.panic {
            std::panic::panic_any("injected digest unwind");
        }
        let rows = self.batches().nth(batch).expect("a counted batch");
        hash_payments(rows, None);
    }
}

/// For large runs, retain the prefix-sorted rows in place and index their
/// calls using one-based positions. The same run serves live execution and
/// transcript sealing. Zero is vacant and no row moves after indexing.
struct DigestRun {
    rows: ChargedBuffer<PaymentDigest>,
    positions: Option<ChargedBuffer<u16>>,
}

impl DigestRun {
    fn new(rows: ChargedBuffer<PaymentDigest>, budget: &AllocationBudget) -> Self {
        let count = rows.as_slice().len();
        // At most four u16 slots per row. Small or underfunded runs use
        // the ordinary call sort and binary search.
        let positions = if count >= 128 {
            ChargedBuffer::new((count * 2).next_power_of_two(), budget).ok()
        } else {
            None
        };
        Self { rows, positions }
    }

    /// A short hash prefix chooses only a starting slot. Always compare
    /// the entire call before returning an occupied slot.
    fn slot(rows: &[PaymentDigest], positions: &[u16], call: &Hash) -> Option<usize> {
        let bytes: &[u8] = call.as_ref();
        let start = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
        (0..48)
            .map(|offset| (start + offset) & (positions.len() - 1))
            .find(|&slot| {
                let pos = usize::from(positions[slot]);
                pos == 0 || rows[pos - 1].call == *call
            })
    }

    fn index_calls(rows: &[PaymentDigest], positions: &mut ChargedBuffer<u16>) -> bool {
        for _ in 0..positions.capacity() {
            positions.push_reserved(0);
        }
        let positions = positions.as_mut_slice();
        for (index, row) in rows.iter().enumerate() {
            let Some(slot) = Self::slot(rows, positions, &row.call) else {
                return false;
            };
            // Duplicate calls keep the original sorted lookup semantics.
            if positions[slot] != 0 {
                return false;
            }
            positions[slot] = u16::try_from(index + 1).expect("bounded payment run");
        }
        true
    }

    /// Bring equal prefixes together and index the calls. An indexed run never moves a row
    /// again, so the pool can complete it behind a shared reference.
    fn arrange(&mut self) -> bool {
        let rows = self.rows.as_mut_slice();
        sort_payments(rows);
        self.positions
            .as_mut()
            .is_some_and(|positions| Self::index_calls(rows, positions))
    }

    fn finish(&mut self, pool: Option<&ThreadPool>) {
        let indexed = self.arrange();
        hash_payments(self.rows.as_slice(), pool);
        if !indexed {
            self.positions = None;
            self.rows
                .as_mut_slice()
                .sort_unstable_by_key(|row| row.call);
        }
    }

    fn lookup(&self, call: &Hash, words: &[u64]) -> Option<Hash> {
        let rows = self.rows.as_slice();
        let index = if let Some(positions) = &self.positions {
            let positions = positions.as_slice();
            let slot = Self::slot(rows, positions, call)?;
            usize::from(positions[slot]).checked_sub(1)?
        } else {
            rows.binary_search_by_key(call, |row| row.call).ok()?
        };
        let row = &rows[index];
        if row.packed() == words {
            row.digest.get()
        } else {
            None
        }
    }
}

/// Only packed words and prepaid scratch cross the worker boundary. A worker never
/// acquires a State borrow, changes a quota, or publishes an execution result.
pub(crate) struct PendingPaymentHashes(DigestRun);

/// Returned only after the worker has finished hashing and indexing all rows.
pub(crate) struct CompletedPaymentHashes(DigestRun);

impl CompletedPaymentHashes {
    /// Expose the second run to live execution and source sealing together.
    pub(crate) fn install(self, prepared: &mut PreparedTransferDigests) {
        let runs = prepared.0.as_mut().and_then(Arc::get_mut);
        runs.expect("original payment plan").rest = Some(self.0);
    }
}

impl PendingPaymentHashes {
    /// Run the prefix on the calling State thread. Always join before handing
    /// back the completed suffix, even if the prefix returns an error or unwinds.
    pub(crate) fn finish_during<T>(
        mut self,
        pool: &ThreadPool,
        execute: impl FnOnce() -> T,
    ) -> (T, CompletedPaymentHashes) {
        let result = pool.in_place_scope(|scope| {
            let run = &mut self.0;
            scope.spawn(move |_| run.finish(Some(pool)));
            execute()
        });
        (result, CompletedPaymentHashes(self.0))
    }
}

impl PreparedTransferDigests {
    #[cfg(test)]
    pub(crate) fn from_signed<'a>(
        sources: impl Iterator<Item = (Hash, &'a SignedTransaction)>,
        pool: Option<&ThreadPool>,
    ) -> Self {
        Self::start_signed(sources, pool, usize::MAX).0
    }

    /// Pack on State, prepare the first run and detach only the remaining
    /// fixed-width rows. Filtering can only move a payment earlier, so the
    /// first `lead` source positions cannot depend on a detached row.
    pub(crate) fn start_signed<'a>(
        sources: impl Iterator<Item = (Hash, &'a SignedTransaction)>,
        pool: Option<&ThreadPool>,
        lead: usize,
    ) -> (Self, Option<PendingPaymentHashes>) {
        let accounts = Accounts::new(sources.size_hint().1.unwrap_or(0), &PREPARATION_BUDGET);
        let payments = sources.filter_map(|(call, tx)| Some((call, Self::payment(tx)?)));
        Self::pack(payments, pool, &PREPARATION_BUDGET, lead, accounts)
    }

    /// One common eligibility check for both the gated and the frozen inputs.
    fn payment(signed: &SignedTransaction) -> Option<&TransferAsset> {
        let Executable::Instructions(instructions) = signed.instructions() else {
            return None;
        };
        let [instruction] = instructions.as_ref() else {
            return None;
        };
        let any = instruction.as_any();
        let payment = if let Some(TransferBox::Asset(payment)) = any.downcast_ref::<TransferBox>() {
            payment
        } else {
            any.downcast_ref::<TransferAsset>()?
        };
        // Bound speculative packing to short key identities. Other accounts
        // and instruction shapes compute the hash during movement preparation.
        let ed25519 = |account: &iroha_data_model::account::AccountId| {
            account.single_key_algorithm() == Ok(iroha_crypto::Algorithm::Ed25519)
        };
        (payment.source.account() == signed.authority()
            && ed25519(signed.authority())
            && ed25519(&payment.destination)
            && !payment.object.is_zero())
        .then_some(payment)
    }

    #[cfg(test)]
    fn prepare<'a>(
        payments: impl Iterator<Item = (Hash, &'a TransferAsset)>,
        pool: Option<&ThreadPool>,
        budget: &AllocationBudget,
    ) -> Self {
        Self::pack(payments, pool, budget, usize::MAX, Accounts::default()).0
    }

    fn pack<'a>(
        payments: impl Iterator<Item = (Hash, &'a TransferAsset)>,
        pool: Option<&ThreadPool>,
        budget: &AllocationBudget,
        lead: usize,
        mut accounts: Accounts,
    ) -> (Self, Option<PendingPaymentHashes>) {
        let lead = if pool.is_some_and(|p| p.current_num_threads() > 1) {
            lead
        } else {
            usize::MAX
        };
        let Some((rows, tail)) = Self::pack_rows(payments, budget, lead, &mut accounts) else {
            return (Self::default(), None);
        };
        let mut first = DigestRun::new(rows, budget);
        first.finish(pool);
        let runs = DigestRuns {
            first,
            rest: None,
            #[cfg(test)]
            panic: false,
        };
        let pending = tail.map(|rows| PendingPaymentHashes(DigestRun::new(rows, budget)));
        accounts.index(budget);
        (Self(Some(Arc::new(runs)), accounts, None), pending)
    }

    /// Both schedules use the same charged rows, capacity ceiling, field
    /// encodings and delimiter. The ordinary schedule also accepts a partial run.
    fn pack_rows<'a>(
        payments: impl Iterator<Item = (Hash, &'a TransferAsset)>,
        budget: &AllocationBudget,
        lead: usize,
        accounts: &mut Accounts,
    ) -> Option<(
        ChargedBuffer<PaymentDigest>,
        Option<ChargedBuffer<PaymentDigest>>,
    )> {
        let mut payments = payments.peekable();
        payments.peek()?;
        // Size a partial plan under contention. This observation is only a hint:
        // ChargedBuffer still admits the entire backing before allocation. A race
        // or a missed row takes the ordinary exact scalar path at both consumers.
        let available = budget.limit_bytes().saturating_sub(budget.reserved_bytes());
        let capacity = payments
            .size_hint()
            .1
            .unwrap_or(MAX_PAYMENTS)
            .min(MAX_PAYMENTS)
            .min(available / size_of::<PaymentDigest>());
        if capacity == 0 {
            return None;
        }
        let first_len = lead.clamp(1, capacity);
        let Ok(mut rows) = ChargedBuffer::new(first_len, budget) else {
            return None;
        };
        let mut tail = None;
        let mut scratch = Vec::new();
        if scratch.try_reserve_exact(MAX_WORDS).is_err() {
            return None;
        }
        for (ordinal, (call, transfer)) in payments.take(capacity).enumerate() {
            scratch.clear();
            if let Some(prefix) = accounts.payment_prefix(transfer, &mut scratch) {
                prefix.pack(&mut scratch, &call);
            } else {
                append_transfer_fields(
                    &mut scratch,
                    transfer.source.account(),
                    &transfer.destination,
                    transfer.source.definition(),
                    &transfer.object,
                    &call,
                );
            }
            if scratch.len() > MAX_WORDS {
                continue;
            }
            let mut words = [0; MAX_WORDS];
            words[..scratch.len()].copy_from_slice(&scratch);
            let row = PaymentDigest {
                call,
                words,
                ordinal: u16::try_from(ordinal).expect("bounded payment count"),
                len: u8::try_from(scratch.len()).expect("bounded payment preimage"),
                digest: DigestCell::default(),
            };
            if rows.as_slice().len() < first_len {
                rows.push_reserved(row);
            } else {
                // A partial allocation still covers its admitted prefix. A
                // missing suffix is hashed at the ordinary live consumer.
                if tail.is_none() {
                    tail = ChargedBuffer::new(capacity - first_len, budget).ok();
                }
                let Some(rest) = &mut tail else { break };
                rest.push_reserved(row);
            }
        }
        Some((rows, tail))
    }

    /// Maximum number of ordinary inputs before the first payment run.
    pub(crate) const OBSERVATION_PREFIX: usize = 128;

    /// Pack a complete payment block on State and let the pool hash it in small batches while
    /// State goes on. The inputs have passed the block gate and each call is its installed
    /// intent. Only State reserves scratch, none of it from an execution allowance, and no
    /// admission receipt is involved.
    pub(crate) fn stage_signed<'a>(
        pool: &ThreadPool,
        sources: impl ExactSizeIterator<Item = Option<(Hash, &'a SignedTransaction)>> + Clone,
    ) -> Option<Self> {
        #[cfg(test)]
        if let Some(budget) = crate::block::valid::payment_overlap_probe::stage() {
            return Self::stage_in(pool, sources, &budget);
        }
        #[cfg(feature = "iroha-core-tests")]
        if STAGING_DISABLED.load(Ordering::Relaxed) {
            return None;
        }
        Self::stage_in(pool, sources, &PREPARATION_BUDGET)
    }

    /// A partial pack or an unsupported input abandons the entire prediction.
    /// Only the ordinary path accepts sparse plans.
    fn stage_in<'a>(
        pool: &ThreadPool,
        sources: impl ExactSizeIterator<Item = Option<(Hash, &'a SignedTransaction)>> + Clone,
        budget: &AllocationBudget,
    ) -> Option<Self> {
        let count = sources.len();
        if !(2 * Self::OBSERVATION_PREFIX..=MAX_PAYMENTS).contains(&count) || !Self::can_stage() {
            return None;
        }
        let lead = Self::staged_lead(count, sources.clone().map(|source| Some(source?.1)));
        let mut accounts = Accounts::new(count, budget);
        let payments = sources.map_while(|source| {
            let (call, tx) = source?;
            if !tx.metadata().is_empty() || tx.attachments().is_some() {
                return None;
            }
            Some((call, Self::payment(tx)?))
        });
        let (rows, tail) = Self::pack_rows(payments, budget, lead, &mut accounts)?;
        let tail = tail?;
        if rows.as_slice().len() != lead || tail.as_slice().len() != count - lead {
            return None;
        }
        let mut first = DigestRun::new(rows, budget);
        let mut rest = DigestRun::new(tail, budget);
        if !first.arrange() || !rest.arrange() || !accounts.index(budget) {
            return None;
        }
        accounts.staged = true;
        let runs = Arc::new(DigestRuns {
            first,
            rest: Some(rest),
            #[cfg(test)]
            panic: crate::block::valid::payment_overlap_probe::panic_digests(),
        });
        let hashing = Ahead::start(pool, Arc::clone(&runs));
        Some(Self(Some(runs), accounts, Some(hashing)))
    }

    /// Both ends must use an ordinary unmetered canonical encoding.
    fn can_stage() -> bool {
        norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && norito::core::default_encode_flags() == norito::core::WireLayout::Compact.code()
    }

    /// Activate only for the identical complete, admitted and unquarantined
    /// call sequence, with its first run ready. Until then even the account
    /// projections are invisible. On a miss cancel the remaining batches and
    /// drop both charges before the ordinary plan tries to reserve.
    pub(crate) fn resume(
        mut self,
        pool: Option<&ThreadPool>,
        lead: usize,
        count: usize,
        frozen_call: impl Fn(usize) -> Option<Hash>,
    ) -> Option<Self> {
        if !self.1.staged || !Self::can_stage() || pool.is_none_or(|p| p.current_num_threads() < 2)
        {
            return None;
        }
        let runs = self.0.as_ref()?;
        let head = runs.first.rows.as_slice();
        let tail = runs.rest.as_ref()?.rows.as_slice();
        if head.len() != lead
            || head.len() + tail.len() != count
            || !head
                .iter()
                .chain(tail)
                .all(|row| frozen_call(usize::from(row.ordinal)) == Some(row.call))
        {
            return None;
        }
        self.2.as_ref()?.finish(lead.div_ceil(STAGED_ROWS));
        self.1.staged = false;
        #[cfg(test)]
        crate::block::valid::payment_overlap_probe::resumed();
        Some(self)
    }

    /// Whether the pool may still be completing the second run of a staged plan.
    pub(crate) fn hashing(&self) -> bool {
        self.2.is_some()
    }

    /// Complete a staged plan, helping with the batches that no worker has claimed.
    pub(crate) fn join(&mut self) {
        if let Some(hashing) = self.2.take() {
            hashing.finish(usize::MAX);
        }
    }

    /// Borrow only empty backing from this block. Both packing paths rebuild
    /// all words, including the delimiter, before lookup. Taking the vector
    /// leaves an empty slot even if a serializer unwinds during preparation.
    pub(crate) fn digest_occurrence(
        &self,
        delta: &TransferDeltaTranscript,
        call: &Hash,
        scratch: &mut PoseidonDigestScratch,
    ) -> Hash {
        let mut work = std::mem::take(scratch);
        if work.words.capacity() == 0 {
            // A missed reservation still uses the ordinary growing packer.
            let _ = work.words.try_reserve_exact(MAX_WORDS);
        }
        let digest = self.digest(delta, call, &mut work);
        if work.words.capacity() <= MAX_WORDS {
            work.words.clear();
            *scratch = work;
        }
        digest
    }

    /// Check every packed word of the actual occurrence, including the call and
    /// padding delimiter. A different fee, callback, or changed input hashes inline.
    pub(crate) fn digest(
        &self,
        delta: &TransferDeltaTranscript,
        call: &Hash,
        scratch: &mut PoseidonDigestScratch,
    ) -> Hash {
        let words = self.occurrence_words(delta, call, scratch);
        self.lookup(call, words)
            .unwrap_or_else(|| Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(words)))
    }

    /// Pack every word of one occurrence from its live fields. A payer whose
    /// prepared payment has the same recipient and amount supplies those words.
    fn occurrence_words<'s>(
        &self,
        delta: &TransferDeltaTranscript,
        call: &Hash,
        scratch: &'s mut PoseidonDigestScratch,
    ) -> &'s [u64] {
        if let Some(prefix) = self.1.delta_prefix(delta) {
            prefix.pack(&mut scratch.words, call);
            scratch.words.as_slice()
        } else {
            scratch.pack(delta, call)
        }
    }

    /// Verify a complete map of prepared singleton payments on workers. They
    /// pack the live fields exactly as the owner would, and a payment matches
    /// only if every packed word is the prepared one. A miss gives the whole
    /// traversal back to the owner, including selection of the first failure
    /// and any missing-digest work.
    pub(crate) fn all_prepared_transcripts_match(
        &self,
        transcripts: &std::collections::BTreeMap<
            Hash,
            Vec<iroha_data_model::fastpq::TransferTranscript>,
        >,
        pool: &ThreadPool,
    ) -> bool {
        let eligible = || {
            norito::core::unmetered_encode_root()
                && norito::core::effective_decode_flags().is_none()
                && norito::core::default_encode_flags() == norito::core::WireLayout::Compact.code()
        };
        if self.1.staged
            || self.0.is_none()
            || transcripts.len() < 256
            || pool.current_num_threads() < 2
            || !eligible()
        {
            return false;
        }
        // BTreeMap's parallel iterator materializes the entire index. Hand out
        // bounded batches of borrows instead, with one packer per worker job.
        let mut entries = transcripts.iter();
        let batches = std::iter::from_fn(|| {
            let first = entries.next()?;
            let rest = std::array::from_fn::<_, 63, _>(|_| entries.next());
            Some((first, rest))
        });
        pool.install(|| {
            batches
                .par_bridge()
                .map_init(PoseidonDigestScratch::default, |scratch, (first, rest)| {
                    scratch.words.clear();
                    if !eligible() || scratch.words.try_reserve_exact(MAX_WORDS).is_err() {
                        return false;
                    }
                    std::iter::once(first)
                        .chain(rest.into_iter().flatten())
                        .all(|(call, bundle)| {
                            let [transcript] = bundle.as_slice() else {
                                return false;
                            };
                            let ([delta], Some(digest)) = (
                                transcript.deltas.as_slice(),
                                transcript.poseidon_preimage_digest,
                            ) else {
                                return false;
                            };
                            // Bind the live typed fields and the entire call, including
                            // the final shared word and delimiter, as in digest().
                            let words = self.occurrence_words(delta, call, scratch);
                            transcript.batch_hash == *call
                                && self.lookup(call, words) == Some(digest)
                        })
                })
                .all(|matched| matched)
        })
    }

    fn lookup(&self, call: &Hash, words: &[u64]) -> Option<Hash> {
        if self.1.staged {
            return None;
        }
        let runs = self.0.as_ref()?;
        runs.rest
            .as_ref()
            .and_then(|run| run.lookup(call, words))
            .or_else(|| runs.first.lookup(call, words))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fastpq::{
        poseidon_preimage_digest, validate_precomputed_transfer_transcript_digests_in_map,
    };
    use iroha_crypto::HashOf;
    use iroha_data_model::{
        NetworkId,
        asset::{AssetDefinitionId, AssetId},
        fastpq::TransferTranscript,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::numeric::Quantity;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
    use std::collections::BTreeMap;

    fn payment() -> (TransferAsset, TransferDeltaTranscript) {
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let amount = Quantity::from(1_u32);
        let payment = TransferAsset::asset_quantity(
            AssetId::new(asset.clone(), ALICE_ID.clone()),
            amount.clone(),
            BOB_ID.clone(),
        );
        let delta = TransferDeltaTranscript {
            from_account: ALICE_ID.clone(),
            to_account: BOB_ID.clone(),
            asset_definition: asset,
            amount,
            from_balance_before: 10u32.into(),
            from_balance_after: 9u32.into(),
            to_balance_before: 0u32.into(),
            to_balance_after: 1u32.into(),
            from_smt_witness: Default::default(),
            to_smt_witness: Default::default(),
        };
        (payment, delta)
    }

    fn signed(payments: Vec<TransferAsset>) -> SignedTransaction {
        TransactionBuilder::new(
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"test genesis",
            ))),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(vec![], None),
        )
        .with_instructions(payments)
        .sign(ALICE_KEYPAIR.private_key())
    }

    /// Another thread sees either no digest or all of it, never the words of an unfinished one.
    #[test]
    fn a_digest_read_while_it_is_written_is_absent_or_complete() {
        let digests: Vec<Hash> = (0..16_384_usize)
            .map(|index| Hash::new(index.to_le_bytes()))
            .collect();
        let cells: Vec<DigestCell> = digests.iter().map(|_| DigestCell::default()).collect();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for (cell, digest) in cells.iter().zip(&digests) {
                    cell.set(*digest);
                }
            });
            start.wait();
            for (cell, digest) in cells.iter().zip(&digests) {
                let found = loop {
                    if let Some(found) = cell.get() {
                        break found;
                    }
                    std::hint::spin_loop();
                };
                assert_eq!(found, *digest);
            }
        });
    }

    /// Pack the full target shape with reusable signed terms and distinct calls,
    /// then abandon the hashing. The second order repeats 128 payers as well,
    /// but only after too many others. Neither case executes any transaction.
    #[test]
    fn staged_lead_matches_both_twenty_thousand_payment_orders() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::account::AccountId;
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"payment order",
        )));
        let (_, delta) = payment();
        // An all-zero seed is not an admissible Ed25519 key.
        let terms: Vec<_> = (1_u16..=384)
            .map(|i| {
                let key = KeyPair::from_seed(i.to_le_bytes().repeat(16), Algorithm::Ed25519);
                let payer = AccountId::new(key.public_key().clone());
                TransactionBuilder::new(
                    network,
                    payer.clone(),
                    FeePaymentIntent::authority(vec![], None),
                )
                .with_instructions([TransferAsset::asset_quantity(
                    AssetId::of(delta.asset_definition.clone(), payer),
                    1_u32,
                    BOB_ID.clone(),
                )])
                .sign(key.private_key())
            })
            .collect();
        let calls: Vec<_> = (0_u32..20_000)
            .map(|i| Hash::new(i.to_le_bytes()))
            .collect();
        let order: Vec<_> = (0..calls.len()).collect();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let budget = AllocationBudget::new(16 << 20);
        for (crowded_start, expected) in [(false, 128), (true, 3_200)] {
            let sources = calls.iter().copied().enumerate().map(|(index, call)| {
                let payer = match (crowded_start, index) {
                    (true, 0..384) => index,
                    _ => index % 128,
                };
                Some((call, &terms[payer]))
            });
            let frozen = PreparedTransferDigests::frozen_lead_for_test(
                &order,
                sources.clone().map(|source| source.unwrap().1),
            );
            assert_eq!(frozen, expected);
            let staged = PreparedTransferDigests::stage_in(&pool, sources, &budget).unwrap();
            assert_eq!(
                staged.0.as_ref().unwrap().first.rows.as_slice().len(),
                expected
            );
            let active = staged
                .resume(Some(&pool), frozen, calls.len(), |i| calls.get(i).copied())
                .unwrap();
            assert!(active.hashing());
            // An unfinished suffix is cancelled, and its charge is back at once.
            drop(active);
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }

    /// State must get every digest whether the pool has hashed all of the rows or is too
    /// busy to hash any. A staged projection serves nobody before its admission.
    #[test]
    fn staged_payments_match_scalar_digests_on_idle_and_blocked_pools() {
        let (transfer, delta) = payment();
        let mut other = transfer.clone();
        other.object = Quantity::from(2_u32);
        let one = signed(vec![transfer]);
        let two = signed(vec![other]);
        let calls: Vec<_> = (0_u32..269).map(|i| Hash::new(i.to_le_bytes())).collect();
        let sources = || {
            calls
                .iter()
                .copied()
                .enumerate()
                .map(|(i, call)| Some((call, if i % 3 == 1 { &two } else { &one })))
        };
        let budget = AllocationBudget::new(1 << 20);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let mut scratch = PoseidonDigestScratch::default();
        let expected: Vec<_> = calls
            .iter()
            .enumerate()
            .map(|(i, call)| {
                let mut delta = delta.clone();
                if i % 3 == 1 {
                    delta.amount = Quantity::from(2_u32);
                }
                (
                    scratch.pack(&delta, call).to_vec(),
                    poseidon_preimage_digest(&delta, call),
                )
            })
            .collect();
        let hashed = |run: &DigestRun| {
            run.rows
                .as_slice()
                .iter()
                .filter(|row| row.digest.get().is_some())
                .count()
        };
        for blocked in [false, true] {
            let gate = crate::block::ahead::tests::BlockedPool::new(&pool, blocked);
            let staged = PreparedTransferDigests::stage_in(&pool, sources(), &budget).unwrap();
            assert!(staged.hashing());
            assert!(staged.multisig_path(&ALICE_ID).is_none());
            assert!(staged.1.delta_prefix(&delta).is_none());
            assert_eq!(staged.lookup(&calls[0], &expected[0].0), None);
            let mut active = staged
                .resume(Some(&pool), 128, calls.len(), |i| calls.get(i).copied())
                .unwrap();
            assert!(active.multisig_path(&ALICE_ID).is_some());
            let runs = active.0.as_ref().unwrap();
            assert_eq!(hashed(&runs.first), 128);
            if blocked {
                // State hashed the lead alone and left the suffix to the pool.
                assert_eq!(hashed(runs.rest.as_ref().unwrap()), 0);
                assert_eq!(active.lookup(&calls[128], &expected[128].0), None);
            }
            active.join();
            assert!(!active.hashing());
            for (call, (words, digest)) in calls.iter().zip(&expected) {
                assert_eq!(active.lookup(call, words), Some(*digest));
                assert!(active.lookup(call, &words[1..]).is_none());
            }
            drop(active);
            // No queued job retains a row or its charge, even if it never ran.
            assert_eq!(budget.reserved_bytes(), 0);
            drop(gate);
        }
    }

    /// A run with a repeated call has no index, and its rows would have to be sorted again
    /// after hashing. Such a run never reaches the pool.
    #[test]
    fn staging_gives_up_on_an_unindexed_run() {
        let (transfer, _) = payment();
        let single = signed(vec![transfer]);
        let budget = AllocationBudget::new(1 << 20);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        for duplicate in [false, true] {
            let sources = (0_u32..256).map(|i| {
                let call = if duplicate && i == 255 { 254 } else { i };
                Some((Hash::new(call.to_le_bytes()), &single))
            });
            let staged = PreparedTransferDigests::stage_in(&pool, sources, &budget);
            assert_eq!(staged.is_some(), !duplicate);
            drop(staged);
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }

    /// Any value a digest can take reads back unchanged, and only a stored one does.
    #[test]
    fn digest_cell_distinguishes_every_digest_from_an_absent_one() {
        let cell = DigestCell::default();
        assert_eq!(cell.get(), None);
        for bytes in [[0; Hash::LENGTH], [u8::MAX; Hash::LENGTH]] {
            let cell = DigestCell::default();
            cell.set(Hash::prehashed(bytes));
            assert_eq!(cell.get(), Some(Hash::prehashed(bytes)));
        }
        // The charged row must not outgrow the full block that the scratch pool admits.
        assert!(size_of::<DigestCell>() <= size_of::<Option<Hash>>());
    }

    /// A late unsupported source, a local meter or a different frozen plan
    /// must leave all backing available to the ordinary execution path.
    #[test]
    fn staged_payment_misses_drop_all_charges_before_fallback() {
        let (transfer, _) = payment();
        let single = signed(vec![transfer.clone()]);
        let multiple = signed(vec![transfer.clone(), transfer]);
        let calls: Vec<_> = (0_u32..256).map(|i| Hash::new(i.to_le_bytes())).collect();
        let budget = AllocationBudget::new(1 << 20);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let stage = |budget: &AllocationBudget, unsupported| {
            let sources = calls.iter().copied().enumerate().map(|(i, call)| {
                Some((
                    call,
                    if unsupported && i == 255 {
                        &multiple
                    } else {
                        &single
                    },
                ))
            });
            PreparedTransferDigests::stage_in(&pool, sources, budget)
        };
        assert!(stage(&budget, true).is_none());
        assert_eq!(budget.reserved_bytes(), 0);
        let bytes = budget.peak_reserved_bytes();
        assert!(bytes > 0);
        let partial = AllocationBudget::new(bytes - 1);
        assert!(stage(&partial, false).is_none());
        assert_eq!(partial.reserved_bytes(), 0);
        drop(stage(&budget, false).unwrap());
        let short_index = AllocationBudget::new(budget.peak_reserved_bytes() - 1);
        assert!(stage(&short_index, false).is_none());
        assert_eq!(short_index.reserved_bytes(), 0);
        let call = |i: usize| calls.get(i).copied();
        for fault in 0..4 {
            let staged = stage(&budget, false).unwrap();
            assert!(
                staged
                    .resume(
                        (fault != 0).then_some(&pool),
                        if fault == 1 { 129 } else { 128 },
                        calls.len(),
                        |i| match (fault, i) {
                            (2, 0) => None,
                            (3, 255) => call(254),
                            _ => call(i),
                        },
                    )
                    .is_none()
            );
            assert_eq!(budget.reserved_bytes(), 0);
        }
        let staged = stage(&budget, false).unwrap();
        let _nested = norito::core::EncodeValueDepthGuard::enter().unwrap();
        assert!(stage(&budget, false).is_none());
        assert!(staged.resume(Some(&pool), 128, calls.len(), call).is_none());
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn payer_prefix_restores_each_call_alignment_and_checks_every_word() {
        let budget = AllocationBudget::new(1 << 20);
        // One through nine signed mantissa bytes. The call can start in
        // the same word as the end of the amount or at the next word.
        for bit in [0, 7, 15, 23, 31, 39, 47, 55, 63] {
            let (mut transfer, mut delta) = payment();
            transfer.object = Quantity::from(1_u64 << bit);
            delta.amount = transfer.object.clone();
            let calls = [
                Hash::new(b"first"),
                Hash::new(b"second"),
                Hash::new(b"unplanned"),
            ];
            let (plan, pending) = PreparedTransferDigests::pack(
                calls[..2].iter().map(|&call| (call, &transfer)),
                None,
                &budget,
                2,
                Accounts::new(8, &budget),
            );
            assert!(pending.is_none());
            assert!(plan.1.delta_prefix(&delta).is_some());
            let mut scratch = PoseidonDigestScratch::default();
            let mut reference = PoseidonDigestScratch::default();
            for (i, call) in calls.iter().enumerate() {
                let expected = poseidon_preimage_digest(&delta, call);
                assert_eq!(plan.digest(&delta, call, &mut scratch), expected);
                assert_eq!(scratch.words.as_slice(), reference.pack(&delta, call));
                assert_eq!(
                    plan.lookup(call, &scratch.words),
                    (i < 2).then_some(expected)
                );
            }
        }
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn occurrence_scratch_reuses_empty_backing_and_drops_oversized_storage() {
        let (transfer, delta) = payment();
        let first = Hash::new(b"prepared payment");
        let second = Hash::new(b"another call");
        let budget = AllocationBudget::new(1 << 20);
        let (plan, _) = PreparedTransferDigests::pack(
            std::iter::once((first, &transfer)),
            None,
            &budget,
            1,
            Accounts::new(8, &budget),
        );
        assert!(plan.1.delta_prefix(&delta).is_some());
        let mut scratch = PoseidonDigestScratch::default();
        let expected = poseidon_preimage_digest(&delta, &first);
        assert_eq!(
            plan.digest_occurrence(&delta, &first, &mut scratch),
            expected
        );
        assert!(scratch.words.is_empty());
        assert_eq!(scratch.words.capacity(), MAX_WORDS);
        let allocation = scratch.words.as_ptr();
        let mut changed = delta.clone();
        changed.amount = 2_u32.into();
        for (actual, call) in [(&changed, first), (&delta, second), (&delta, first)] {
            assert_eq!(
                plan.digest_occurrence(actual, &call, &mut scratch),
                poseidon_preimage_digest(actual, &call)
            );
            assert!(scratch.words.is_empty());
            assert_eq!(scratch.words.as_ptr(), allocation);
        }
        // Even if the scalar path needed a larger packing allocation, the
        // next transaction cannot retain it or use any of its previous words.
        scratch.words = vec![u64::MAX; MAX_WORDS + 1];
        assert_eq!(
            plan.digest_occurrence(&delta, &first, &mut scratch),
            expected
        );
        assert_eq!(scratch.words.capacity(), 0);
        drop(plan);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn payer_prefix_rechecks_typed_bindings_and_codec_scope() {
        let (transfer, delta) = payment();
        let mut different = transfer.clone();
        different.destination = ALICE_ID.clone();
        let budget = AllocationBudget::new(1 << 20);
        let first = Hash::new(b"first");
        let second = Hash::new(b"same payer, new recipient");
        let (plan, _) = PreparedTransferDigests::pack(
            [(first, &transfer), (second, &different)].into_iter(),
            None,
            &budget,
            2,
            Accounts::new(8, &budget),
        );
        let mut scratch = PoseidonDigestScratch::default();
        let mut changed = delta.clone();
        changed.to_account = different.destination;
        assert!(plan.1.delta_prefix(&changed).is_none());
        assert_eq!(
            plan.lookup(&second, scratch.pack(&changed, &second)),
            Some(poseidon_preimage_digest(&changed, &second))
        );
        let mut changed = delta.clone();
        changed.from_account = BOB_ID.clone();
        assert!(plan.1.delta_prefix(&changed).is_none());
        let mut changed = delta.clone();
        changed.asset_definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "lily".parse().unwrap(),
        );
        assert!(plan.1.delta_prefix(&changed).is_none());
        let mut changed = delta.clone();
        for amount in [
            "0.1".parse().unwrap(),
            Quantity::from(2_u32),
            Quantity::from(1_u128 << 71),
        ] {
            changed.amount = amount;
            assert!(plan.1.delta_prefix(&changed).is_none());
            assert_eq!(
                plan.digest(&changed, &first, &mut scratch),
                poseidon_preimage_digest(&changed, &first)
            );
        }
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
            || assert!(plan.1.delta_prefix(&delta).is_none()),
        );
        {
            let _layout = norito::core::WireLayoutGuard::enter(norito::core::WireLayout::Dense);
            assert!(plan.1.delta_prefix(&delta).is_none());
        }
        assert!(plan.1.delta_prefix(&delta).is_some());
    }

    #[test]
    fn full_width_quantity_fits_the_reserved_ed25519_preimage() {
        // 153 decimal digits require all 64 mantissa bytes. Use the maximum
        // scale as well, with a nonzero final digit to keep it canonical.
        let amount: Quantity = format!("{}.{}", "9".repeat(125), "9".repeat(28))
            .parse()
            .unwrap();
        let (mut payment, mut delta) = payment();
        payment.object = amount.clone();
        delta.amount = amount;
        let signed = signed(vec![payment]);
        let call = Hash::new(b"maximum width");
        let mut scratch = PoseidonDigestScratch::default();
        let words = scratch.pack(&delta, &call);
        assert!(words.len() <= MAX_WORDS);
        let prepared = PreparedTransferDigests::from_signed(std::iter::once((call, &signed)), None);
        assert_eq!(
            prepared.lookup(&call, words),
            Some(poseidon_preimage_digest(&delta, &call))
        );
    }

    #[test]
    fn only_single_key_ed25519_payments_are_packed() {
        let (payment, _) = payment();
        let call = Hash::new(b"packed accounts");
        let plan = |destination: iroha_data_model::account::AccountId| {
            let transfer = TransferAsset::asset_quantity(
                payment.source.clone(),
                payment.object.clone(),
                destination,
            );
            let signed = signed(vec![transfer]);
            PreparedTransferDigests::from_signed(std::iter::once((call, &signed)), None)
                .0
                .is_some()
        };
        assert!(plan(BOB_ID.clone()));
        let secp256k1 =
            iroha_crypto::KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Secp256k1)
                .unwrap();
        assert!(!plan(iroha_data_model::account::AccountId::new(
            secp256k1.public_key().clone()
        )));
        let policy = iroha_data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha_data_model::account::MultisigMember::new(
                    ALICE_KEYPAIR.public_key().clone(),
                    1,
                )
                .unwrap(),
            ],
        )
        .unwrap();
        assert!(!plan(iroha_data_model::account::AccountId::new_multisig(
            policy
        )));
    }

    #[test]
    fn varying_shared_prefixes_always_match_each_independent_digest() {
        let mut rows = (0..64)
            .map(|index| {
                let mut words = [0; MAX_WORDS];
                let len = 5 + index % (MAX_WORDS - 4);
                words[2] = (index / 16) as u64;
                words[4] = (index / 8) as u64;
                words[len - 1] = index as u64;
                PaymentDigest {
                    call: Hash::new(index.to_le_bytes()),
                    words,
                    ordinal: u16::try_from(index).unwrap(),
                    len: u8::try_from(len).unwrap(),
                    digest: DigestCell::default(),
                }
            })
            .collect::<Vec<_>>();
        sort_payments(&mut rows);
        hash_payments(&rows, None);
        for row in rows {
            assert_eq!(
                row.digest.get(),
                Some(Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(
                    row.packed()
                )))
            );
        }
    }

    /// Unequal depths and sibling groups that share a long payer prefix.
    fn ragged_rows() -> Vec<PaymentDigest> {
        // One prefix ends at each possible depth. The largest sibling group
        // spans several worker chunks and differs only in its private suffix.
        (0..97_usize)
            .rev()
            .map(|index| {
                let mut words = [7; MAX_WORDS];
                let len = 5 + index.min(MAX_WORDS - 5);
                words[len - 1] = index as u64;
                if index >= 80 {
                    words[21] = (index % 3) as u64;
                }
                PaymentDigest {
                    call: Hash::new(index.to_le_bytes()),
                    words,
                    ordinal: u16::try_from(index).unwrap(),
                    len: u8::try_from(len).unwrap(),
                    digest: DigestCell::default(),
                }
            })
            .collect()
    }

    #[test]
    fn nested_ragged_and_repeated_prefixes_match_scalar_across_workers() {
        let mut rows = ragged_rows();
        for workers in [1, 2, 5] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            hash_payments(&[], Some(&pool));
            rows.rotate_left(37);
            sort_payments(&mut rows);
            hash_payments(&rows, Some(&pool));
            for row in &mut rows {
                assert_eq!(
                    std::mem::take(&mut row.digest).get(),
                    Some(Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(
                        row.packed()
                    ))),
                    "length {} on {workers} workers",
                    row.len
                );
            }
        }
    }

    #[test]
    fn signed_native_payments_match_the_actual_preimage_in_both_worker_modes() {
        let (payment, delta) = payment();
        let single = signed(vec![payment.clone()]);
        let double = signed(vec![payment.clone(), payment]);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let calls = [
            Hash::new(b"first"),
            Hash::new(b"second"),
            Hash::new(b"multi"),
        ];
        let mut scratch = PoseidonDigestScratch::default();
        for pool in [None, Some(&pool)] {
            let hints = PreparedTransferDigests::from_signed(
                calls.into_iter().zip([&single, &single, &double]),
                pool,
            );
            assert_eq!(hints.0.as_ref().unwrap().first.rows.as_slice().len(), 2);
            for call in &calls[..2] {
                let expected = poseidon_preimage_digest(&delta, call);
                assert_eq!(
                    hints.lookup(call, scratch.pack(&delta, call)),
                    Some(expected)
                );
                assert_eq!(hints.digest(&delta, call, &mut scratch), expected);
                let mut changes = [delta.clone(), delta.clone(), delta.clone(), delta.clone()];
                changes[0].from_account = BOB_ID.clone();
                changes[1].to_account = ALICE_ID.clone();
                changes[2].asset_definition = AssetDefinitionId::derive_from_components(
                    DomainId::try_new("wonderland", "universal").unwrap(),
                    "tulip".parse().unwrap(),
                );
                changes[3].amount = 2u32.into();
                for changed in changes {
                    assert_eq!(hints.lookup(call, scratch.pack(&changed, call)), None);
                    assert_eq!(
                        hints.digest(&changed, call, &mut scratch),
                        poseidon_preimage_digest(&changed, call)
                    );
                }
            }
            assert_eq!(
                hints.lookup(&calls[2], scratch.pack(&delta, &calls[2])),
                None
            );
            assert_eq!(
                hints.lookup(&calls[1], scratch.pack(&delta, &calls[0])),
                None
            );
        }
    }

    #[test]
    fn ordered_digest_join_exposes_only_complete_runs_and_preserves_source_order() {
        let (payment, delta) = payment();
        let single = signed(vec![payment.clone()]);
        let mixed = signed(vec![payment.clone(), payment]);
        let calls = (0_u32..97)
            .map(|i| Hash::new(i.to_le_bytes()))
            .collect::<Vec<_>>();
        for threads in [1, 2, 5] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let (mut plan, pending) = PreparedTransferDigests::start_signed(
                calls
                    .iter()
                    .enumerate()
                    .map(|(n, call)| (*call, if n % 7 == 0 { &mixed } else { &single })),
                Some(&pool),
                17,
            );
            assert_eq!(pending.is_some(), threads > 1);
            let caller = std::thread::current().id();
            let mut scratch = PoseidonDigestScratch::default();
            if let Some(pending) = pending {
                let (observed, completed) = pending.finish_during(&pool, || {
                    assert_eq!(std::thread::current().id(), caller);
                    // Even an early completion is invisible to this child.
                    assert!(
                        plan.lookup(&calls[96], scratch.pack(&delta, &calls[96]))
                            .is_none()
                    );
                    (0..17)
                        .filter(|&i| {
                            plan.lookup(&calls[i], scratch.pack(&delta, &calls[i]))
                                .is_some()
                        })
                        .collect::<Vec<_>>()
                });
                assert_eq!(observed, (0..17).filter(|i| i % 7 != 0).collect::<Vec<_>>());
                completed.install(&mut plan);
            }
            for (i, call) in calls.iter().enumerate() {
                let exact = poseidon_preimage_digest(&delta, call);
                assert_eq!(
                    plan.lookup(call, scratch.pack(&delta, call)),
                    (i % 7 != 0).then_some(exact)
                );
                assert_eq!(plan.digest(&delta, call, &mut scratch), exact);
                let mut changed = delta.clone();
                changed.amount = Quantity::from(3_u32);
                assert!(plan.lookup(call, scratch.pack(&changed, call)).is_none());
            }
        }
    }

    #[test]
    fn call_index_checks_full_preimages_and_releases_failed_indexes() {
        let (payment, delta) = payment();
        let mut changed = delta.clone();
        changed.amount = 2_u32.into();
        let mut scratch = PoseidonDigestScratch::default();
        let row_bytes = 128 * size_of::<PaymentDigest>();
        let index_bytes = 256 * size_of::<u16>();
        // Probe from the last slot through zero. One more collision than
        // the bound must abandon the entire index, as must a duplicate.
        for (collisions, duplicate, funded, indexed) in [
            (48, false, true, true),
            (49, false, true, false),
            (48, true, true, false),
            (48, false, false, false),
        ] {
            let call = |index: u8| {
                let mut bytes = [0; Hash::LENGTH];
                bytes[0] = if index < collisions { 255 } else { index };
                bytes[2] = index;
                Hash::prehashed(bytes)
            };
            let mut calls = (0..128).map(call).collect::<Vec<_>>();
            if duplicate {
                calls[127] = calls[0];
            }
            let budget = AllocationBudget::new(row_bytes + if funded { index_bytes } else { 0 });
            let plan = PreparedTransferDigests::prepare(
                calls.iter().map(|&hash| (hash, &payment)),
                None,
                &budget,
            );
            let run = &plan.0.as_ref().unwrap().first;
            assert_eq!(run.positions.is_some(), indexed);
            assert_eq!(
                budget.reserved_bytes(),
                row_bytes + if indexed { index_bytes } else { 0 }
            );
            for hash in [calls[0], calls[47], calls[48], calls[127]] {
                let words = scratch.pack(&delta, &hash);
                assert_eq!(
                    plan.lookup(&hash, words),
                    Some(poseidon_preimage_digest(&delta, &hash))
                );
                assert_eq!(plan.lookup(&hash, &words[..words.len() - 1]), None);
                assert_eq!(plan.lookup(&call(255), words), None);
                assert_eq!(plan.lookup(&hash, scratch.pack(&changed, &hash)), None);
            }
            drop(plan);
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }

    #[test]
    fn ordered_digest_refusal_and_unwind_retire_both_charged_runs() {
        let (payment, _) = payment();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let run_bytes = 128 * size_of::<PaymentDigest>() + 256 * size_of::<u16>();
        let budget = AllocationBudget::new(2 * run_bytes);
        for unwind in [false, true] {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let (plan, pending) = PreparedTransferDigests::pack(
                    (0_u32..256).map(|i| (Hash::new(i.to_le_bytes()), &payment)),
                    Some(&pool),
                    &budget,
                    128,
                    Accounts::default(),
                );
                assert_eq!(budget.reserved_bytes(), budget.limit_bytes());
                let (refused, tail) = pending.unwrap().finish_during(&pool, || {
                    if unwind {
                        panic!("abandoned State prefix");
                    }
                    Err::<(), _>("original refusal")
                });
                assert!(plan.0.as_ref().unwrap().rest.is_none());
                drop(tail);
                assert_eq!(budget.reserved_bytes(), run_bytes);
                refused
            }));
            if unwind {
                let error = result.unwrap_err();
                assert_eq!(
                    error.downcast_ref::<&str>(),
                    Some(&"abandoned State prefix")
                );
            } else {
                assert_eq!(result.unwrap(), Err("original refusal"));
            }
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }

    #[test]
    fn full_block_preparation_covers_the_tail_and_releases_its_charge() {
        let (payment, delta) = payment();
        let count = 20_000_usize;
        let lead = 3_200;
        let bytes = count * size_of::<PaymentDigest>() + (8_192 + 65_536) * size_of::<u16>();
        assert!(2 * bytes <= PREPARATION_BUDGET.limit_bytes());
        let budget = AllocationBudget::new(bytes);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let call = |index: usize| Hash::new(index.to_le_bytes());
        let (mut hints, pending) = PreparedTransferDigests::pack(
            (0..count).map(|index| (call(index), &payment)),
            Some(&pool),
            &budget,
            lead,
            Accounts::default(),
        );
        let ((), tail) = pending.unwrap().finish_during(&pool, || ());
        tail.install(&mut hints);
        assert_eq!(budget.reserved_bytes(), bytes);
        let mut scratch = PoseidonDigestScratch::default();
        for index in [0, 2_047, 2_048, lead - 1, lead, 4_096, count - 1] {
            let hash = call(index);
            assert_eq!(
                hints.lookup(&hash, scratch.pack(&delta, &hash)),
                Some(poseidon_preimage_digest(&delta, &hash))
            );
        }
        drop(hints);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn partial_plan_under_contention_hashes_unprepared_calls_inline() {
        let (payment, delta) = payment();
        let calls = [
            Hash::new(b"first"),
            Hash::new(b"second"),
            Hash::new(b"third"),
        ];
        let budget = AllocationBudget::new(3 * size_of::<PaymentDigest>());
        let competing = ChargedBuffer::<PaymentDigest>::new(1, &budget).unwrap();
        let hints = PreparedTransferDigests::prepare(
            calls.into_iter().map(|hash| (hash, &payment)),
            None,
            &budget,
        );
        assert_eq!(budget.reserved_bytes(), budget.limit_bytes());
        drop(competing);
        let mut scratch = PoseidonDigestScratch::default();
        for (index, hash) in calls.iter().enumerate() {
            let expected = poseidon_preimage_digest(&delta, hash);
            assert_eq!(
                hints.lookup(hash, scratch.pack(&delta, hash)),
                (index < 2).then_some(expected)
            );
            assert_eq!(hints.digest(&delta, hash, &mut scratch), expected);
        }
    }

    #[test]
    fn parallel_seal_rechecks_every_prepared_call_and_returns_misses_to_the_owner() {
        let (payment, delta) = payment();
        let calls: Vec<_> = (0_u32..257).map(|i| Hash::new(i.to_le_bytes())).collect();
        let budget = AllocationBudget::new(1 << 20);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let (mut plan, pending) = PreparedTransferDigests::pack(
            calls.iter().map(|&call| (call, &payment)),
            Some(&pool),
            &budget,
            129,
            Accounts::new(8, &budget),
        );
        let ((), completed) = pending.unwrap().finish_during(&pool, || ());
        completed.install(&mut plan);
        let authority_digest = super::super::authority_digest(&ALICE_ID);
        let mut scratch = PoseidonDigestScratch::default();
        let mut transcripts = calls
            .into_iter()
            .map(|call| {
                (
                    call,
                    vec![TransferTranscript {
                        batch_hash: call,
                        authority_digest,
                        deltas: vec![delta.clone()],
                        poseidon_preimage_digest: Some(plan.digest(&delta, &call, &mut scratch)),
                    }],
                )
            })
            .collect::<BTreeMap<_, _>>();
        let reserved = budget.reserved_bytes();
        assert!(plan.all_prepared_transcripts_match(&transcripts, &pool));
        assert_eq!(
            validate_precomputed_transfer_transcript_digests_in_map(&transcripts, &plan),
            Ok(false)
        );
        {
            let _guard =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            assert!(!plan.all_prepared_transcripts_match(&transcripts, &pool));
        }
        // The last batch has a single entry. It must be checked even on an
        // otherwise complete plan and the supplied value must never be repaired.
        let key = *transcripts.last_key_value().unwrap().0;
        let original = transcripts[&key][0].clone();
        for mutation in 0..5 {
            let row = &mut transcripts.get_mut(&key).unwrap()[0];
            *row = original.clone();
            match mutation {
                0 => row.poseidon_preimage_digest = Some(Hash::new(b"substituted")),
                1 => row.poseidon_preimage_digest = None,
                2 => row.deltas[0].amount = Quantity::from(2_u32),
                3 => row.batch_hash = Hash::new(b"another call"),
                _ => row.deltas.push(delta.clone()),
            }
            let before = row.clone();
            assert!(!plan.all_prepared_transcripts_match(&transcripts, &pool));
            assert_eq!(transcripts[&key][0], before);
        }
        // The inventory skips its own shape check after a match, so none of
        // the shapes which that check refuses may ever match.
        let mut empty = original.clone();
        empty.deltas.clear();
        let mut foreign = original.clone();
        foreign.batch_hash = Hash::new(b"another call");
        for bundle in [
            Vec::new(),
            vec![empty.clone()],
            vec![original.clone(), empty],
            vec![original, foreign],
        ] {
            transcripts.insert(key, bundle);
            assert!(!plan.all_prepared_transcripts_match(&transcripts, &pool));
        }
        assert_eq!(budget.reserved_bytes(), reserved);
        drop(plan);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    /// Only a payer's first payment prepares its account words. Payments of any
    /// other amount or recipient must match on workers as well, and a change of
    /// any live field, call or digest must still return the map to its owner.
    #[test]
    fn parallel_seal_packs_payments_that_no_account_projection_fits() {
        let (one, first) = payment();
        let mut two = one.clone();
        two.object = Quantity::from(70_000_u32);
        two.destination = iroha_test_samples::CARPENTER_ID.clone();
        let mut second = first.clone();
        second.amount = two.object.clone();
        second.to_account = two.destination.clone();
        let calls: Vec<_> = (0_u32..300).map(|i| Hash::new(i.to_le_bytes())).collect();
        let chosen = |index: usize| {
            if index.is_multiple_of(3) {
                (&one, &first)
            } else {
                (&two, &second)
            }
        };
        let budget = AllocationBudget::new(1 << 20);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let (mut plan, pending) = PreparedTransferDigests::pack(
            calls
                .iter()
                .enumerate()
                .map(|(i, &call)| (call, chosen(i).0)),
            Some(&pool),
            &budget,
            129,
            Accounts::new(8, &budget),
        );
        let ((), completed) = pending.unwrap().finish_during(&pool, || ());
        completed.install(&mut plan);
        assert!(plan.1.delta_prefix(&first).is_some());
        assert!(plan.1.delta_prefix(&second).is_none());
        let authority_digest = super::super::authority_digest(&ALICE_ID);
        let mut transcripts = calls
            .iter()
            .enumerate()
            .map(|(i, &call)| {
                let delta = chosen(i).1;
                (
                    call,
                    vec![TransferTranscript {
                        batch_hash: call,
                        authority_digest,
                        deltas: vec![delta.clone()],
                        poseidon_preimage_digest: Some(poseidon_preimage_digest(delta, &call)),
                    }],
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert!(plan.all_prepared_transcripts_match(&transcripts, &pool));
        assert_eq!(
            validate_precomputed_transfer_transcript_digests_in_map(&transcripts, &plan),
            Ok(false)
        );
        // Input 1 has no account projection.
        let key = calls[1];
        let original = transcripts[&key][0].clone();
        for mutation in 0..5 {
            let row = &mut transcripts.get_mut(&key).unwrap()[0];
            *row = original.clone();
            match mutation {
                0 => row.poseidon_preimage_digest = Some(Hash::new(b"substituted")),
                1 => row.poseidon_preimage_digest = None,
                2 => row.deltas[0].amount = Quantity::from(70_001_u32),
                3 => row.deltas[0].to_account = BOB_ID.clone(),
                _ => row.batch_hash = Hash::new(b"another call"),
            }
            assert!(!plan.all_prepared_transcripts_match(&transcripts, &pool));
        }
        transcripts.insert(key, vec![original]);
        assert!(plan.all_prepared_transcripts_match(&transcripts, &pool));
    }

    #[test]
    fn allocation_refusal_falls_back_and_a_supplied_digest_cannot_seed_the_plan() {
        let (payment, delta) = payment();
        let call = Hash::new(b"payment");
        let candidates = [(call, &payment)];
        let empty = PreparedTransferDigests::prepare(
            candidates.into_iter(),
            None,
            &AllocationBudget::new(0),
        );
        assert!(empty.0.is_none());
        let expected = poseidon_preimage_digest(&delta, &call);
        assert_eq!(
            empty.digest(&delta, &call, &mut Default::default()),
            expected
        );
        let hints =
            PreparedTransferDigests::prepare(candidates.into_iter(), None, &PREPARATION_BUDGET);
        let mut transcripts = BTreeMap::from([(
            call,
            vec![TransferTranscript {
                batch_hash: call,
                authority_digest: super::super::authority_digest(&ALICE_ID),
                deltas: vec![delta],
                poseidon_preimage_digest: Some(expected),
            }],
        )]);
        assert_eq!(
            validate_precomputed_transfer_transcript_digests_in_map(&transcripts, &hints),
            Ok(false)
        );
        transcripts.get_mut(&call).unwrap()[0].poseidon_preimage_digest =
            Some(Hash::new(b"corrupt digest"));
        assert!(
            validate_precomputed_transfer_transcript_digests_in_map(&transcripts, &hints).is_err()
        );
        transcripts.get_mut(&call).unwrap()[0].poseidon_preimage_digest = None;
        assert_eq!(
            validate_precomputed_transfer_transcript_digests_in_map(&transcripts, &hints),
            Ok(true)
        );
    }
}
