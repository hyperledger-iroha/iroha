//! Pre-effect custody for ordinary canonical carrier membership: its source
//! hashes and the tip they become.

use super::{
    storage_transactions::{PrepaidTip, array_layout, funded_buffer},
    *,
};
use iroha_allocation::{AllocationBudget, AllocationRefusal, AllocationReservation, ChargedBuffer};
use std::alloc::Layout;

/// The exact signed source, its fixed, originally funded membership hashes and
/// the bytes of the tip staged from them.
///
/// Both are reserved together before acquiring the block owner. The hashes are
/// populated against that owner's pre-block World and retained until the
/// metadata tail; the tip takes its bytes from here whenever it is staged.
pub(super) struct PrepaidOrdinaryCarrierMembership {
    source_header: BlockHeader,
    filled_source: Option<Hash>,
    /// Nonzero instead of a digest when the second half holds the original order.
    ordered_len: usize,
    hashes: ChargedBuffer<HashOf<TransactionEntrypoint>>,
    tip: PrepaidTip,
}

impl PrepaidOrdinaryCarrierMembership {
    fn maximum_hash_count(entrypoints: usize) -> Result<usize, MembershipAdmissionError> {
        entrypoints
            .checked_mul(2)
            .ok_or_else(|| MembershipAdmissionError::Capacity(AllocationRefusal::DemandOverflow))
    }

    /// The source hashes, then the largest tip they can become.
    fn layouts(maximum: usize) -> Result<[Layout; 3], MembershipAdmissionError> {
        let [shell, keys] = PrepaidTip::layouts(maximum)?;
        Ok([
            array_layout::<HashOf<TransactionEntrypoint>>(maximum)?,
            shell,
            keys,
        ])
    }

    /// Admit everything this carrier's membership needs from the history pool.
    pub(super) fn reserve(
        source: &SignedBlock,
        budget: &AllocationBudget,
    ) -> Result<Self, MembershipAdmissionError> {
        Self::reserve_with(source, budget, funded_buffer)
    }

    fn reserve_with(
        source: &SignedBlock,
        budget: &AllocationBudget,
        allocate: impl FnOnce(
            usize,
            &mut AllocationReservation,
        ) -> Result<
            ChargedBuffer<HashOf<TransactionEntrypoint>>,
            MembershipAdmissionError,
        >,
    ) -> Result<Self, MembershipAdmissionError> {
        let maximum = Self::maximum_hash_count(source.external_entrypoint_count())?;
        // One admission for both. A refusal of the second part alone would
        // return the first, and that return would wake this refusal's own retry.
        let mut reservation = budget
            .try_reserve_layouts(Self::layouts(maximum)?)
            .map_err(MembershipAdmissionError::Capacity)?;
        Ok(Self {
            source_header: source.header(),
            filled_source: None,
            ordered_len: 0,
            hashes: allocate(maximum, &mut reservation)?,
            tip: PrepaidTip::new(reservation),
        })
    }

    /// Authenticate sealed-reveal aliases once, before any effect or durable append.
    pub(super) fn fill_from_preblock(
        &mut self,
        world: &WorldBlock<'_>,
        source: &SignedBlock,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        if self.source_header != source.header() {
            return Err(ivm::error::ExecutionDeferral::LocalInvariantViolation.into());
        }
        self.filled_source = None;
        self.ordered_len = 0;
        self.hashes.truncate(0);
        let entries = source.external_entrypoints_slice();
        let ordered = !self.source_header.is_genesis()
            && entries.len() >= 256
            && entries.len() <= self.hashes.capacity() / 2
            && entries
                .iter()
                .all(|entry| matches!(entry, TransactionEntrypoint::External(_)));
        let mut binding = Hash::new([]);
        crate::tx::for_each_canonical_carrier_membership_hash(
            world,
            source.header().height().get(),
            entries,
            |carrier, alias| {
                // The outer identity already covers a reveal's complete signed transaction
                // and salt. Bind in source order before staging sorts the funded slice.
                if !ordered {
                    binding = Hash::new_from_chunks(&[binding.as_ref(), carrier.as_ref()]);
                }
                self.hashes
                    .append(std::slice::from_ref(&carrier))
                    .and_then(|()| self.hashes.append(alias.as_slice()))
                    .expect("two funded identities per canonical entrypoint");
            },
        )?;
        if ordered {
            for index in 0..entries.len() {
                self.hashes.push_reserved(self.hashes.as_slice()[index]);
            }
            self.ordered_len = entries.len();
        } else {
            self.filled_source = Some(binding);
        }
        Ok(())
    }

    /// A partial fill can never authorize the output tail.
    fn matches(&self, source: &SignedBlock) -> Result<bool, MergeLedgerCommitError> {
        if self.source_header != source.header()
            || (self.ordered_len == 0 && self.filled_source.is_none())
        {
            return Ok(false);
        }
        let mut original = self.hashes.as_slice()[self.ordered_len..].iter();
        let mut same = true;
        let mut binding = Hash::new([]);
        for entrypoint in source.network_entrypoints() {
            if let Some(carrier) = crate::tx::carrier_outer_identity(entrypoint)
                .map_err(MergeLedgerCommitError::ExecutionDeferred)?
            {
                if self.ordered_len != 0 {
                    // Still visit the suffix so a later encoding refusal wins.
                    same &= original.next() == Some(&carrier);
                } else {
                    binding = Hash::new_from_chunks(&[binding.as_ref(), carrier.as_ref()]);
                }
            }
        }
        if self.ordered_len != 0 {
            return Ok(same && original.next().is_none());
        }
        Ok(self.filled_source == Some(binding))
    }

    /// The membership rows and the tip that they fund. Only these rows may be
    /// sorted during replay staging.
    fn rows_and_tip(&mut self) -> (&mut [HashOf<TransactionEntrypoint>], &mut PrepaidTip) {
        let rows = if self.ordered_len == 0 {
            self.hashes.as_mut_slice()
        } else {
            &mut self.hashes.as_mut_slice()[..self.ordered_len]
        };
        (rows, &mut self.tip)
    }

    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.hashes.capacity()
    }
}

#[cfg(test)]
impl StateBlock<'_> {
    /// Bytes a block start reserves together for `carrier` from the history pool.
    pub(crate) fn carrier_membership_bytes_for_test(carrier: &SignedBlock) -> usize {
        PrepaidOrdinaryCarrierMembership::maximum_hash_count(carrier.external_entrypoint_count())
            .and_then(PrepaidOrdinaryCarrierMembership::layouts)
            .expect("fixture carrier layouts")
            .iter()
            .map(Layout::size)
            .sum()
    }
}

impl StateBlock<'_> {
    /// Stage the exact signed ordinary source from its original funded backing.
    ///
    /// This is shared by the output seal and the later carrier metadata tail;
    /// repeat staging checks the same source and reuses the already charged tip.
    /// The block prepaid that tip at its start, so neither call needs the pool.
    pub(crate) fn stage_prepaid_ordinary_carrier_membership(
        &mut self,
        signed_block: &SignedBlock,
        height: NonZeroUsize,
    ) -> Result<(), MergeLedgerCommitError> {
        if let Some(mut prepaid) = self.ordinary_carrier_membership_source.take() {
            let result = prepaid.matches(signed_block).and_then(|matches| {
                if !matches {
                    return Err(MergeLedgerCommitError::ExecutionBatchInvalid(
                        "ordinary membership source differs from its signed carrier".to_owned(),
                    ));
                }
                let (rows, tip) = prepaid.rows_and_tip();
                self.stage_canonical_carrier_membership_from_slice(rows, height, Some(tip))
            });
            // Repeat staging may sort this slice. The signed source binding is
            // independent of its order and needs no second pending-record read.
            self.ordinary_carrier_membership_source = Some(prepaid);
            result
        } else if signed_block.external_entrypoints_slice().is_empty() {
            // Only a block started without its carrier, such as a rehearsal or a
            // fixture, prepaid nothing. It has no ordinary source to stage.
            self.stage_canonical_carrier_membership_from_slice(&mut [], height, None)
        } else {
            Err(MergeLedgerCommitError::MembershipAdmission(
                storage_transactions::MembershipAdmissionError::SourceNotFunded,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::{
        block::builder::BlockBuilder,
        prelude::{Log, TransactionBuilder},
        transaction::FeePaymentIntent,
    };
    use iroha_primitives::nonzero;

    fn signed_source() -> SignedBlock {
        let transaction = TransactionBuilder::new(
            iroha_data_model::NetworkId::from_genesis_hash(
                HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"source test network")),
            ),
            iroha_test_samples::ALICE_ID.clone(),
            FeePaymentIntent::authority(vec![], None),
        )
        .with_instructions([Log::new(
            iroha_data_model::prelude::Level::INFO,
            "allocator refusal".to_owned(),
        )])
        .sign(iroha_test_samples::ALICE_KEYPAIR.private_key());
        let mut builder = BlockBuilder::new(BlockHeader::new(nonzero!(1_u64), None, None, 1, 0));
        builder.push_transaction(transaction);
        builder.build_with_signature(0, iroha_test_samples::ALICE_KEYPAIR.private_key())
    }

    #[test]
    fn maximum_alias_count_is_checked_before_any_allocation() {
        assert_eq!(
            PrepaidOrdinaryCarrierMembership::maximum_hash_count(1).unwrap(),
            2
        );
        assert!(matches!(
            PrepaidOrdinaryCarrierMembership::maximum_hash_count(usize::MAX),
            Err(MembershipAdmissionError::Capacity(
                AllocationRefusal::DemandOverflow
            ))
        ));
    }

    /// The paid slice exposed to replay staging can be sorted repeatedly
    /// without destroying the evidence of the original order.
    #[test]
    fn prepaid_external_order_survives_sorting_and_rejects_same_header_substitution() {
        let world = World::new();
        let overlay = world.block();
        let mut builder = BlockBuilder::new(BlockHeader::new(nonzero!(2_u64), None, None, 1, 0));
        for index in 0..257 {
            let tx = TransactionBuilder::new(
                iroha_data_model::NetworkId::from_genesis_hash(
                    HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                        b"source test network",
                    )),
                ),
                iroha_test_samples::ALICE_ID.clone(),
                FeePaymentIntent::authority(vec![], None),
            )
            .with_instructions([Log::new(
                iroha_data_model::prelude::Level::INFO,
                format!("carrier {index}"),
            )])
            .sign(iroha_test_samples::ALICE_KEYPAIR.private_key());
            builder.push_transaction(tx);
        }
        let source =
            builder.build_with_signature(0, iroha_test_samples::ALICE_KEYPAIR.private_key());
        let bytes = source.encode_wire().unwrap();
        let demand = StateBlock::carrier_membership_bytes_for_test(&source);
        assert!(demand > 2 * 514 * size_of::<HashOf<TransactionEntrypoint>>());
        let short = AllocationBudget::new(demand - 1);
        assert!(PrepaidOrdinaryCarrierMembership::reserve(&source, &short).is_err());
        assert_eq!(short.reserved_bytes(), 0);
        let budget = AllocationBudget::new(demand);
        let mut prepaid = PrepaidOrdinaryCarrierMembership::reserve(&source, &budget).unwrap();
        let paid = budget.reserved_bytes();
        assert!(!prepaid.matches(&source).unwrap());
        prepaid.fill_from_preblock(&overlay, &source).unwrap();
        assert_eq!(prepaid.ordered_len, 257);
        assert!(prepaid.filled_source.is_none());
        let mut expected: Vec<_> = source.network_input_hashes().collect();
        assert_eq!(prepaid.rows_and_tip().0, expected.as_slice());
        expected.sort_unstable();
        for _ in 0..2 {
            prepaid.rows_and_tip().0.sort_unstable();
            assert_eq!(prepaid.rows_and_tip().0, expected.as_slice());
            assert!(prepaid.matches(&source).unwrap());
        }
        for index in [0, 128, 256] {
            let mut other = source.clone();
            let mut entries = source.external_entrypoints_cloned().collect::<Vec<_>>();
            entries.swap(index, (index + 1) % 257);
            other.set_external_entrypoints(entries);
            other.replace_header_for_testing(source.header());
            assert!(!prepaid.matches(&other).unwrap());
        }
        assert_eq!(budget.reserved_bytes(), paid);
        assert_eq!(source.encode_wire().unwrap(), bytes);
        // Duplicates are positions, not a set. Sorting the replay half must
        // preserve multiplicity and order in the other half.
        let mut duplicate = source.clone();
        let mut entries = source.external_entrypoints_cloned().collect::<Vec<_>>();
        entries[1] = entries[0].clone();
        duplicate.set_external_entrypoints(entries);
        duplicate.replace_header_for_testing(source.header());
        prepaid.fill_from_preblock(&overlay, &duplicate).unwrap();
        prepaid.rows_and_tip().0.sort_unstable();
        assert!(prepaid.matches(&duplicate).unwrap());
        assert!(!prepaid.matches(&source).unwrap());

        // Mismatch at 1, then a cold last carrier that refuses encoding.
        use norito::codec::{DecodeAll, Encode};
        let cold = SignedBlock::decode_all(&mut Encode::encode(&source).as_slice()).unwrap();
        for tx in cold.external_transactions().take(256) {
            let _ = tx.hash_as_entrypoint();
        }
        let outcome = norito::core::with_bounded_encode_work(
            norito::core::EncodeWorkLimits {
                max_frame_bytes: 1 << 20,
                max_byte_visits: 1,
                max_operations: usize::MAX,
                max_depth: 64,
            },
            || {
                assert!(matches!(prepaid.matches(&cold),
                    Err(MergeLedgerCommitError::ExecutionDeferred(reason))
                    if reason.reason() == ivm::error::ExecutionDeferral::ActiveMemoryCapacity));
                Ok(())
            },
        );
        assert!(matches!(
            outcome,
            Err(norito::core::BoundedEncodeWorkError::Refused(
                norito::core::EncodeWorkRefusal::ByteVisits
            ))
        ));
        assert!(!prepaid.matches(&cold).unwrap());
        assert_eq!(budget.reserved_bytes(), paid);
        drop(prepaid);
        assert_eq!(budget.reserved_bytes(), 0);

        // A reveal can add an alias, so its source keeps the chained binding.
        let mut revealed = source.clone();
        let mut entries = source.external_entrypoints_cloned().collect::<Vec<_>>();
        let Some(TransactionEntrypoint::External(signed)) = entries.pop() else {
            unreachable!()
        };
        entries.push(TransactionEntrypoint::SealedReveal(
            iroha_data_model::transaction::signed::SealedTransactionReveal::new(
                Hash::new(b"sealed tail"),
                signed,
                [7; 32],
            ),
        ));
        revealed.set_external_entrypoints(entries);
        revealed.replace_header_for_testing(source.header());
        let mut chained = PrepaidOrdinaryCarrierMembership::reserve(&revealed, &budget).unwrap();
        chained.fill_from_preblock(&overlay, &revealed).unwrap();
        assert_eq!(chained.ordered_len, 0);
        assert!(chained.filled_source.is_some());
        assert!(chained.matches(&revealed).unwrap());
        assert!(!chained.matches(&source).unwrap());
        drop(chained);

        let small = signed_source();
        let mut ordinary = PrepaidOrdinaryCarrierMembership::reserve(&small, &budget).unwrap();
        ordinary.fill_from_preblock(&overlay, &small).unwrap();
        assert_eq!(ordinary.ordered_len, 0);
        assert!(ordinary.filled_source.is_some());
        assert!(ordinary.matches(&small).unwrap());
    }

    #[test]
    fn allocator_refusal_preserves_unspent_original_pool_and_source() {
        let source = signed_source();
        let original_hash = source.hash();
        let budget = AllocationBudget::new(1024);
        let requested_bytes = Layout::array::<HashOf<TransactionEntrypoint>>(2)
            .unwrap()
            .size();
        let error =
            PrepaidOrdinaryCarrierMembership::reserve_with(&source, &budget, |maximum, _| {
                assert_eq!(maximum, 2);
                Err(MembershipAdmissionError::Allocator { requested_bytes })
            })
            .err()
            .expect("injected allocator refusal must be local");
        assert!(matches!(
            error,
            MembershipAdmissionError::Allocator {
                requested_bytes: actual
            } if actual == requested_bytes
        ));
        assert_eq!(budget.reserved_bytes(), 0);
        assert_eq!(source.hash(), original_hash);
        let admitted = PrepaidOrdinaryCarrierMembership::reserve(&source, &budget)
            .expect("same signed source retries with the unchanged pool");
        assert_eq!(admitted.capacity(), 2);
        drop(admitted);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
