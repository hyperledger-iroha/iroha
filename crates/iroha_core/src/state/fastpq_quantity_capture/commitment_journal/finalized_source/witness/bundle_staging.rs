//! Short-lived encoding of the retained witness's exact ordered transcript bundles.

use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::{block::consensus::ExecWitness, fastpq::TransferTranscriptBundle};
use norito::core::{self as codec, Encoder, Error, SerializePayload};
use rayon::prelude::*;
use std::sync::LazyLock;

// Local scratch never competes with the original witness's execution credit.
// Eight ordinary bundles share one buffer, including its length and the
// individual length prefixes. Long private paths can simply miss this bound.
pub(super) static BUDGET: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(16 * 1024 * 1024));
const PER_CHUNK: usize = 8;
const BYTES: usize = 768 * PER_CHUNK - size_of::<u16>();

struct Chunk {
    bytes: [u8; BYTES],
    len: u16,
}

/// Each worker emits only consecutive framed elements of the V1 vector.
struct Elements<'a>(&'a [TransferTranscriptBundle]);

impl SerializePayload for Elements<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        for bundle in self.0 {
            codec::write_len_prefixed(writer, bundle)?;
        }
        Ok(())
    }
}

struct Bundles {
    count: u64,
    chunks: ChargedBuffer<Chunk>,
}

impl SerializePayload for Bundles {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        codec::write_seq_len(writer, self.count)?;
        for chunk in self.chunks.as_slice() {
            writer.write_all(&chunk.bytes[..usize::from(chunk.len)])?;
        }
        Ok(())
    }
}

/// The original borrow binds the staged sequence to all other witness fields.
pub(super) struct Staged<'a> {
    wire: &'a ExecWitness,
    bundles: Bundles,
}

fn eligible() -> bool {
    codec::unmetered_encode_root()
        && codec::effective_decode_flags().is_none()
        && !codec::prepaid_validation_active()
        && codec::default_encode_flags() == codec::header_flags::COMPACT_LEN
}

impl<'a> Staged<'a> {
    pub(super) fn prepare(
        wire: &'a ExecWitness,
        workers: &rayon::ThreadPool,
        budget: &AllocationBudget,
    ) -> Option<Self> {
        let bundles = &wire.fastpq_transcripts;
        if bundles.len() < 256 || workers.current_num_threads() < 2 || !eligible() {
            return None;
        }
        let limit = codec::max_archive_len();
        let count = u64::try_from(bundles.len()).ok()?;
        let mut chunks = ChargedBuffer::new(bundles.len().div_ceil(PER_CHUNK), budget).ok()?;
        for _ in 0..chunks.capacity() {
            chunks.push_reserved(Chunk {
                bytes: [0; BYTES],
                len: 0,
            });
        }
        let complete = workers.install(|| {
            chunks
                .as_mut_slice()
                .par_iter_mut()
                .zip_eq(bundles.par_chunks(PER_CHUNK))
                .with_min_len(8)
                .all(|(chunk, rows)| {
                    if !eligible() || codec::max_archive_len() != limit {
                        return false;
                    }
                    let Ok(Some(len)) = norito::codec::encode_adaptive_into_scratch(
                        &Elements(rows),
                        &mut chunk.bytes,
                    ) else {
                        return false;
                    };
                    let Ok(len) = u16::try_from(len) else {
                        return false;
                    };
                    chunk.len = len;
                    true
                })
        });
        (complete && eligible() && codec::max_archive_len() == limit).then_some(Self {
            wire,
            bundles: Bundles { count, chunks },
        })
    }
}

impl SerializePayload for Staged<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let ExecWitness {
            reads,
            writes,
            fastpq_transcripts: _,
            fastpq_batches,
        } = self.wire;
        codec::write_len_prefixed(writer, reads)?;
        codec::write_len_prefixed(writer, writes)?;
        codec::write_len_prefixed(writer, &self.bundles)?;
        codec::write_len_prefixed(writer, fastpq_batches)
    }
}

#[cfg(test)]
mod tests {
    use super::super::captured_witness_hash;
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        asset::AssetDefinitionId,
        block::consensus::ExecKv,
        fastpq::{TransferDeltaTranscript, TransferTranscript},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    fn witness(count: u32) -> ExecWitness {
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let mut wire = ExecWitness {
            reads: vec![ExecKv {
                key: vec![1],
                value: vec![2; 130],
            }],
            writes: vec![ExecKv {
                key: vec![2],
                value: vec![3; 2049],
            }],
            ..Default::default()
        };
        // Distinct opaque digest fields exercise framing and order. The
        // actual producer validates supplied digests before witness capture.
        for i in 0..count {
            let entry_hash = Hash::new(i.to_le_bytes());
            let delta = TransferDeltaTranscript {
                from_account: ALICE_ID.clone(),
                to_account: BOB_ID.clone(),
                asset_definition: asset.clone(),
                amount: 1_u32.into(),
                from_balance_before: (count - i).into(),
                from_balance_after: (count - i - 1).into(),
                to_balance_before: i.into(),
                to_balance_after: (i + 1).into(),
                from_smt_witness: Default::default(),
                to_smt_witness: Default::default(),
            };
            wire.fastpq_transcripts.push(TransferTranscriptBundle {
                entry_hash,
                transcripts: vec![TransferTranscript {
                    batch_hash: entry_hash,
                    authority_digest: Hash::new(b"authority"),
                    poseidon_preimage_digest: Some(Hash::new(i.to_be_bytes())),
                    deltas: vec![delta],
                }],
            });
        }
        wire
    }

    #[test]
    fn staged_bundle_hash_preserves_order_private_paths_and_full_block_bytes() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let budget = AllocationBudget::new(BUDGET.limit_bytes());
        for count in [257, 20_000] {
            let mut wire = witness(count);
            let bundle = &mut wire.fastpq_transcripts[PER_CHUNK];
            bundle.transcripts[0].deltas[0]
                .to_smt_witness
                .siblings
                .push([0x81; 32]);
            bundle.transcripts.push(bundle.transcripts[0].clone());
            let stage = Staged::prepare(&wire, &pool, &budget).expect("all bundles fit");
            assert!(budget.reserved_bytes() > 0);
            assert!(
                norito::codec::encode_adaptive(&stage) == norito::codec::encode_adaptive(&wire)
            );
            drop(stage);
            assert_eq!(budget.reserved_bytes(), 0);
            assert_eq!(
                captured_witness_hash(&wire, Some(&pool)),
                HashOf::new(&wire)
            );
        }
    }

    #[test]
    fn staged_bundle_hash_refuses_partial_chunks_and_incompatible_scopes() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let budget = AllocationBudget::new(1 << 20);
        let mut wire = witness(257);
        assert!(Staged::prepare(&wire, &pool, &AllocationBudget::new(1)).is_none());
        assert!(Staged::prepare(&witness(255), &pool, &budget).is_none());
        let original = HashOf::new(&wire);
        assert_eq!(captured_witness_hash(&wire, None), original);
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            assert!(Staged::prepare(&wire, &pool, &budget).is_none());
        });
        codec::with_bounded_encode_work(
            codec::EncodeWorkLimits {
                max_frame_bytes: 1 << 20,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 128,
            },
            || {
                assert!(Staged::prepare(&wire, &pool, &budget).is_none());
                Ok(())
            },
        )
        .unwrap();
        {
            let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
            assert!(Staged::prepare(&wire, &pool, &budget).is_none());
        }
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build_scoped(
                |thread| {
                    let _depth = codec::EncodeValueDepthGuard::enter().unwrap();
                    thread.run();
                },
                |nested| {
                    assert!(Staged::prepare(&wire, nested, &budget).is_none());
                    assert_eq!(captured_witness_hash(&wire, Some(nested)), original);
                },
            )
            .unwrap();
        wire.fastpq_transcripts.last_mut().unwrap().transcripts[0].deltas[0]
            .from_smt_witness
            .path_bits
            .resize(BYTES, 1);
        assert!(Staged::prepare(&wire, &pool, &budget).is_none());
        assert_eq!(budget.reserved_bytes(), 0);
        let changed = captured_witness_hash(&wire, Some(&pool));
        assert_ne!(changed, original);
        assert_eq!(changed, HashOf::new(&wire));
    }
}
