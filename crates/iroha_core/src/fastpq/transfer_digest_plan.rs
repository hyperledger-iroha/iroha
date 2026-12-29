//! Block-local CPU preparation for the state-independent portion of native transfers.

mod accounts;
use super::{
    Hash, PoseidonDigestScratch, TransferDeltaTranscript, append_transfer_fields, halo2_poseidon,
};
use accounts::Accounts;
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::{
    asset::instructions::TransferAsset,
    isi::TransferBox,
    transaction::{Executable, SignedTransaction},
};
use rayon::{ThreadPool, prelude::*};
use std::sync::LazyLock;

// Cover a full large proposal. The separate process-wide scratch pool fits two
// concurrent 20,000-payment plans without consuming State execution credits.
const MAX_PAYMENTS: usize = 32_768;
const MAX_WORDS: usize = 40;
const _: () = assert!(MAX_PAYMENTS <= u16::MAX as usize && MAX_WORDS <= u8::MAX as usize);
static PREPARATION_BUDGET: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(16 * 1024 * 1024));

struct PaymentDigest {
    call: Hash,
    words: [u64; MAX_WORDS],
    // A byte covers the fixed preimage. On 64-bit hosts this saves eight
    // bytes per row, enough for the optional call index below.
    len: u8,
    digest: Option<Hash>,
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
}

// Walk a compressed radix tree over sorted pairs, without allocating nodes.
// The first and last rows determine the common prefix of the entire slice.
// Absorb it once before distributing branches, even across worker boundaries.
fn hash_payment_chunk(
    rows: &mut [PaymentDigest],
    state: halo2_poseidon::PoseidonWordPrefix,
    depth: usize,
    grain: usize,
) {
    // A singleton has no more shared work. Finish directly from the
    // inherited state without comparing its remaining pairs to themselves.
    if let [row] = rows {
        row.digest = Some(Hash::prehashed(
            state.hash_suffix(&row.packed()[2 * depth..]),
        ));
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
        let start = 2 * shared;
        let finish = |row: &mut PaymentDigest| {
            row.digest = Some(Hash::prehashed(state.hash_suffix(&row.packed()[start..])));
        };
        if rows.len() > grain {
            rows.par_chunks_mut(grain)
                .for_each(|chunk| chunk.iter_mut().for_each(finish));
        } else {
            rows.iter_mut().for_each(finish);
        }
        return;
    }
    // None groups the rows that end here. Every other child shares at least
    // one more pair, so recursion is bounded by the packed preimage width.
    let same_branch =
        |a: &PaymentDigest, b: &PaymentDigest| a.prefix().get(shared) == b.prefix().get(shared);
    let branch = |chunk: &mut [PaymentDigest]| hash_payment_chunk(chunk, state, shared, grain);
    if rows.len() > grain {
        rows.par_chunk_by_mut(same_branch).for_each(branch);
    } else {
        rows.chunk_by_mut(same_branch).for_each(branch);
    }
}

fn hash_payments(rows: &mut [PaymentDigest], pool: Option<&ThreadPool>) {
    rows.sort_unstable_by(|left, right| left.prefix().cmp(right.prefix()));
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
#[derive(Default)]
pub(crate) struct PreparedTransferDigests(Option<DigestRuns>, Accounts);

/// The first run is ready before the first input. The second is detached for
/// parallel preparation and is visible to readers only after the scoped join.
/// The rows of both runs are admitted before either optional index.
struct DigestRuns {
    first: DigestRun,
    rest: Option<DigestRun>,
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

    fn finish(&mut self, pool: Option<&ThreadPool>) {
        let rows = self.rows.as_mut_slice();
        hash_payments(rows, pool);
        if let Some(positions) = &mut self.positions
            && Self::index_calls(rows, positions)
        {
            return;
        }
        self.positions = None;
        rows.sort_unstable_by_key(|row| row.call);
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
            row.digest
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
        prepared.0.as_mut().expect("original payment plan").rest = Some(self.0);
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
        let payments = sources.filter_map(|(call, signed)| {
            let Executable::Instructions(instructions) = signed.instructions() else {
                return None;
            };
            let [instruction] = instructions.as_ref() else {
                return None;
            };
            let any = instruction.as_any();
            let payment =
                if let Some(TransferBox::Asset(payment)) = any.downcast_ref::<TransferBox>() {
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
            .then_some((call, payment))
        });
        Self::pack(payments, pool, &PREPARATION_BUDGET, lead, accounts)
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
        let mut payments = payments.peekable();
        if payments.peek().is_none() {
            return (Self::default(), None);
        }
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
            return (Self::default(), None);
        }
        let first_len = if pool.is_some_and(|p| p.current_num_threads() > 1) {
            lead.clamp(1, capacity)
        } else {
            capacity
        };
        let Ok(mut rows) = ChargedBuffer::new(first_len, budget) else {
            return (Self::default(), None);
        };
        let mut tail = None;
        let mut scratch = Vec::new();
        if scratch.try_reserve_exact(MAX_WORDS).is_err() {
            return (Self::default(), None);
        }
        for (call, transfer) in payments.take(capacity) {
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
                len: u8::try_from(scratch.len()).expect("bounded payment preimage"),
                digest: None,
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
        let mut first = DigestRun::new(rows, budget);
        first.finish(pool);
        let runs = DigestRuns { first, rest: None };
        let pending = tail.map(|rows| PendingPaymentHashes(DigestRun::new(rows, budget)));
        accounts.index(budget);
        (Self(Some(runs), accounts), pending)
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
        let words = if let Some(prefix) = self.1.delta_prefix(delta) {
            prefix.pack(&mut scratch.words, call);
            scratch.words.as_slice()
        } else {
            scratch.pack(delta, call)
        };
        self.lookup(call, words)
            .unwrap_or_else(|| Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(words)))
    }

    /// Verify a complete map of prepared singleton payments without serializing
    /// any fields on workers. A miss gives the whole traversal back to the owner,
    /// including selection of the first failure and any missing-digest work.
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
        if self.0.is_none()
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
                .map_init(Vec::new, |words, (first, rest)| {
                    words.clear();
                    if !eligible() || words.try_reserve_exact(MAX_WORDS).is_err() {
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
                            let Some(prefix) = self.1.delta_prefix(delta) else {
                                return false;
                            };
                            // Bind the live typed fields and the entire call, including
                            // the final shared word and delimiter, as in digest().
                            prefix.pack(words, call);
                            transcript.batch_hash == *call
                                && self.lookup(call, words) == Some(digest)
                        })
                })
                .all(|matched| matched)
        })
    }

    fn lookup(&self, call: &Hash, words: &[u64]) -> Option<Hash> {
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
                    len: u8::try_from(len).unwrap(),
                    digest: None,
                }
            })
            .collect::<Vec<_>>();
        hash_payments(&mut rows, None);
        for row in rows {
            assert_eq!(
                row.digest,
                Some(Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(
                    row.packed()
                )))
            );
        }
    }

    #[test]
    fn nested_ragged_and_repeated_prefixes_match_scalar_across_workers() {
        // One prefix ends at each possible depth. The largest sibling group
        // spans several worker chunks and differs only in its private suffix.
        let mut rows = (0..97_usize)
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
                    len: u8::try_from(len).unwrap(),
                    digest: None,
                }
            })
            .collect::<Vec<_>>();
        for workers in [1, 2, 5] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            hash_payments(&mut [], Some(&pool));
            rows.rotate_left(37);
            hash_payments(&mut rows, Some(&pool));
            for row in &mut rows {
                assert_eq!(
                    row.digest.take(),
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
        assert_eq!(budget.reserved_bytes(), reserved);
        drop(plan);
        assert_eq!(budget.reserved_bytes(), 0);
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
