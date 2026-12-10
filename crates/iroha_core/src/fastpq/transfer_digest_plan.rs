//! Block-local CPU preparation for the state-independent portion of native transfers.

use super::{
    Hash, PoseidonDigestScratch, TransferDeltaTranscript, append_transfer_fields, halo2_poseidon,
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::{
    asset::instructions::TransferAsset,
    isi::TransferBox,
    transaction::{Executable, SignedTransaction},
};
use rayon::{ThreadPool, prelude::*};
use std::sync::LazyLock;

// This optional scratch has its own process-wide bound. Competing attempts or an
// allocator refusal simply hash inline. Scratch never consumes State execution credits.
const MAX_PAYMENTS: usize = 2048;
const MAX_WORDS: usize = 40;
static PREPARATION_BUDGET: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(4 * MAX_PAYMENTS * size_of::<PaymentDigest>()));

struct PaymentDigest {
    call: Hash,
    words: [u64; MAX_WORDS],
    len: usize,
    digest: Option<Hash>,
}

impl PaymentDigest {
    // A 32-byte call hash and the byte delimiter occupy the last five words.
    // Rounding down to a whole sponge block also works for unaligned fields.
    fn prefix(&self) -> &[u64] {
        let end = self.len.saturating_sub(5) & !1;
        &self.words[..end]
    }
}

// In lexicographic order all rows sharing a prefix are contiguous. Keep the
// sponge states down the previous row's path; only the new branch needs work.
fn hash_payment_chunk(rows: &mut [PaymentDigest]) {
    if let [row] = rows {
        row.digest = Some(Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(
            &row.words[..row.len],
        )));
        return;
    }
    let mut previous = &[][..];
    let mut states = [halo2_poseidon::PoseidonWordPrefix::new(&[]); MAX_WORDS / 2 + 1];
    for row in rows {
        let prefix_len = row.prefix().len();
        let (pairs, _) = row.words[..prefix_len].as_chunks::<2>();
        let shared = pairs
            .iter()
            .zip(previous)
            .take_while(|(a, b)| a == b)
            .count();
        for i in shared..pairs.len() {
            states[i + 1] = states[i].extend(std::slice::from_ref(&pairs[i]));
        }
        row.digest = Some(Hash::prehashed(
            states[pairs.len()].hash_suffix(&row.words[prefix_len..row.len]),
        ));
        previous = pairs;
    }
}

/// Locally computed hashes, retained only through validation of the original block.
#[derive(Default)]
pub(crate) struct PreparedTransferDigests(Option<ChargedBuffer<PaymentDigest>>);

impl PreparedTransferDigests {
    /// Pack admitted signed payments on the caller's thread, then hash independent
    /// field-word arrays on the existing pipeline pool. No worker reads State.
    pub(crate) fn from_signed<'a>(
        sources: impl Iterator<Item = (Hash, &'a SignedTransaction)>,
        pool: Option<&ThreadPool>,
    ) -> Self {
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
        Self::prepare(payments, pool, &PREPARATION_BUDGET)
    }

    fn prepare<'a>(
        payments: impl Iterator<Item = (Hash, &'a TransferAsset)>,
        pool: Option<&ThreadPool>,
        budget: &AllocationBudget,
    ) -> Self {
        let mut payments = payments.take(MAX_PAYMENTS).peekable();
        if payments.peek().is_none() {
            return Self::default();
        }
        let capacity = payments
            .size_hint()
            .1
            .unwrap_or(MAX_PAYMENTS)
            .min(MAX_PAYMENTS);
        let Ok(mut rows) = ChargedBuffer::new(capacity, budget) else {
            return Self::default();
        };
        let mut scratch = Vec::new();
        if scratch.try_reserve_exact(MAX_WORDS).is_err() {
            return Self::default();
        }
        for (call, transfer) in payments {
            scratch.clear();
            append_transfer_fields(
                &mut scratch,
                transfer.source.account(),
                &transfer.destination,
                transfer.source.definition(),
                &transfer.object,
                &call,
            );
            if scratch.len() > MAX_WORDS {
                continue;
            }
            let mut words = [0; MAX_WORDS];
            words[..scratch.len()].copy_from_slice(&scratch);
            let row = PaymentDigest {
                call,
                words,
                len: scratch.len(),
                digest: None,
            };
            if rows.try_push(row).is_err() {
                break;
            }
        }
        let rows_slice = rows.as_mut_slice();
        rows_slice.sort_unstable_by(|left, right| left.prefix().cmp(right.prefix()));
        match pool {
            Some(pool) if rows_slice.len() > 1 => {
                let chunk_len = rows_slice
                    .len()
                    .div_ceil(pool.current_num_threads())
                    .clamp(1, 32);
                pool.install(|| {
                    rows_slice
                        .par_chunks_mut(chunk_len)
                        .for_each(hash_payment_chunk)
                });
            }
            _ => hash_payment_chunk(rows_slice),
        }
        rows.as_mut_slice().sort_unstable_by_key(|row| row.call);
        Self(Some(rows))
    }

    /// Check every packed word of the actual occurrence, including the call and
    /// padding delimiter. A different fee, callback, or changed input hashes inline.
    pub(crate) fn digest(
        &self,
        delta: &TransferDeltaTranscript,
        call: &Hash,
        scratch: &mut PoseidonDigestScratch,
    ) -> Hash {
        let words = scratch.pack(delta, call);
        self.lookup(call, words)
            .unwrap_or_else(|| Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(words)))
    }

    fn lookup(&self, call: &Hash, words: &[u64]) -> Option<Hash> {
        let rows = self.0.as_ref()?.as_slice();
        let row = &rows[rows.binary_search_by_key(call, |row| row.call).ok()?];
        if &row.words[..row.len] == words {
            row.digest
        } else {
            None
        }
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
                    len,
                    digest: None,
                }
            })
            .collect::<Vec<_>>();
        rows.sort_unstable_by(|a, b| a.prefix().cmp(b.prefix()));
        hash_payment_chunk(&mut rows);
        for row in rows {
            assert_eq!(
                row.digest,
                Some(Hash::prehashed(halo2_poseidon::hash_u64_words_bytes(
                    &row.words[..row.len]
                )))
            );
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
            assert_eq!(hints.0.as_ref().unwrap().as_slice().len(), 2);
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
